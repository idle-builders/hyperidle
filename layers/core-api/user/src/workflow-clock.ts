import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import type { ActionContext, SearchDocumentsRunFn } from "./action-types.js";
import { nextCronMatch, parseCron } from "./cron.js";
import type { EditTaskFn } from "./workflow-fire.js";
import { claimWorkflowRun, listDueWorkflows } from "./workflows-store.js";

const logger = createLogger({ pkg: "user.workflow-clock" });

export interface WorkflowClockDeps {
	readonly editTask: EditTaskFn;
	readonly searchDocuments: SearchDocumentsRunFn;
}

export interface WorkflowClockConfig {
	/** Default 30s poll cadence. */
	readonly tickIntervalMs?: number;
}

export interface WorkflowClock {
	readonly stop: () => void;
}

function parseSteps(
	stepsJson: string,
): Array<{ who: { type: "program"; program: string } | { type: "agent"; agentId: string } }> {
	try {
		return JSON.parse(stepsJson) as Array<{
			who: { type: "program"; program: string } | { type: "agent"; agentId: string };
		}>;
	} catch {
		return [];
	}
}

/**
 * A due schedule fires as SYSTEM_ACTOR_ID creating a task, then
 * `next_run_at` moves on whether or not anyone acts.
 */
async function fireSchedule(
	db: HyperIdleDb,
	eventBus: EventBus,
	wf: {
		readonly id: string;
		readonly teamId: string;
		readonly name: string;
		readonly schedule: string | null;
		readonly nextRunAt: string | null;
		readonly steps: string;
	},
	deps: WorkflowClockDeps,
): Promise<void> {
	if (wf.nextRunAt === null || wf.schedule === null) return;

	const steps = parseSteps(wf.steps);
	const step = steps[0];
	if (!step) return;

	// @lore: next_run_at moves before firing, and only if still due — a restart or a second clock never fires twice
	const nowDate = new Date();
	let nextRunAt: string | null;
	try {
		nextRunAt = nextCronMatch(parseCron(wf.schedule), nowDate).toISOString();
	} catch {
		nextRunAt = null;
	}
	const claimed = await claimWorkflowRun(db, wf.id, wf.nextRunAt, {
		nextRunAt,
		updatedAt: nowDate.toISOString(),
	});
	if (!claimed) return;

	const now = nowDate.toISOString();
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };

	// Look up prompt doc for description and sourceDocumentId
	const docsResult = await deps.searchDocuments(ctx, {
		parent: { kind: "workflow", id: wf.id },
		slot: "prompt",
	});
	const promptDoc = docsResult.ok ? docsResult.data[0] : undefined;
	const description = promptDoc
		? `${promptDoc.body}\n\nFired by: schedule ${wf.schedule}`
		: `Scheduled: ${wf.schedule}`;

	const result = await deps.editTask(ctx, {
		title: wf.name,
		teamId: wf.teamId,
		description,
		sourceDocumentId: promptDoc?.id,
		state: "accepted",
		...(step.who.type === "program"
			? { startRun: true, program: step.who.program }
			: { ownerAgentId: step.who.agentId }),
	});
	if (!result.ok) {
		logger.error("workflow clock: edit_task failed", {
			workflowId: wf.id,
			problems: result.problems,
		});
	}
}

export async function tick(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowClockDeps,
): Promise<void> {
	const now = new Date().toISOString();
	const due = await listDueWorkflows(db, now);
	for (const wf of due) {
		await fireSchedule(db, eventBus, wf, deps);
	}
}

export function startWorkflowClock(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowClockDeps,
	config?: WorkflowClockConfig,
): WorkflowClock {
	const intervalMs = config?.tickIntervalMs ?? 30_000;
	let tickRunning = false;
	const intervalId = setInterval(() => {
		if (tickRunning) return;
		tickRunning = true;
		void tick(db, eventBus, deps)
			.catch((error) => {
				logger.error("workflow clock tick failed", {
					error: error instanceof Error ? error.message : String(error),
				});
			})
			.finally(() => {
				tickRunning = false;
			});
	}, intervalMs);
	return {
		stop: () => clearInterval(intervalId),
	};
}

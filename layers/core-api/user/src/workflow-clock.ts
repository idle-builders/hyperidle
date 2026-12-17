import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { EventBus } from "@hyperidle/event-bus";
import type { SearchDocumentsRunFn } from "./action-types.js";
import { nextCronMatch, parseCron } from "./cron.js";
import { type EditTaskFn, startWorkflowTask } from "./workflow-fire.js";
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

/**
 * Advance a due schedule before firing it as SYSTEM_ACTOR_ID.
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

	await startWorkflowTask(db, eventBus, wf, deps, nowDate.toISOString(), `schedule ${wf.schedule}`);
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

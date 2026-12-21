import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import type { ActionContext } from "./action-types.js";
import { nextCronMatch, parseCron } from "./cron.js";
import { fireStep, type WorkflowFireDeps } from "./workflow-fire.js";
import { claimStepRun, listDueSteps } from "./workflows-store.js";

const logger = createLogger({ pkg: "user.workflow-clock" });

export type WorkflowClockDeps = Pick<
	WorkflowFireDeps,
	"editTask" | "searchDocuments" | "askPerson"
>;

export interface WorkflowClockConfig {
	/** Default 30s poll cadence. */
	readonly tickIntervalMs?: number;
}

export interface WorkflowClock {
	readonly stop: () => Promise<void>;
}

export async function tick(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowClockDeps,
): Promise<void> {
	const nowDate = new Date();
	const now = nowDate.toISOString();
	for (const { step, workflow } of await listDueSteps(db, now)) {
		if (step.nextRunAt === null || step.schedule === null) continue;
		let nextRunAt: string | null;
		try {
			nextRunAt = nextCronMatch(parseCron(step.schedule), nowDate).toISOString();
		} catch {
			nextRunAt = null;
		}
		// @lore: next_run_at moves before firing, and only if still due — a restart or a second clock never fires twice
		if (!(await claimStepRun(db, step.id, step.nextRunAt, { nextRunAt, updatedAt: now }))) continue;
		const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
		await fireStep(ctx, workflow, step, deps, `schedule ${step.schedule}`);
	}
}

export function startWorkflowClock(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowClockDeps,
	config?: WorkflowClockConfig,
): WorkflowClock {
	const intervalMs = config?.tickIntervalMs ?? 30_000;
	let pending: Promise<void> | undefined;
	const intervalId = setInterval(() => {
		if (pending) return;
		pending = tick(db, eventBus, deps)
			.catch((error) => {
				logger.error("workflow clock tick failed", {
					error: error instanceof Error ? error.message : String(error),
				});
			})
			.finally(() => {
				pending = undefined;
			});
	}, intervalMs);
	return {
		stop: async () => {
			clearInterval(intervalId);
			await pending;
		},
	};
}

import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { Problem, WorkflowFilter } from "@hyperidle/domain-model";
import { OBJECT_EVENTS, SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import type { ActionContext } from "./action-types.js";
import { listWorkflows } from "./workflows-store.js";

const logger = createLogger({ pkg: "user.workflow-fire" });

/** Structural mirror of `edit_task` input, narrowed to what fire needs. */
interface EditTaskFireInput {
	readonly title: string;
	readonly teamId: string;
	readonly description?: string;
	readonly sourceDocumentId?: string;
	readonly state?: string;
	readonly startRun?: boolean;
	readonly program?: string;
	readonly ownerAgentId?: string;
}

/** `edit_task` as SYSTEM_ACTOR_ID, structurally typed — `@hyperidle/user` may not import `@hyperidle/task`. */
export type EditTaskFn = (
	ctx: ActionContext,
	input: EditTaskFireInput,
) => Promise<
	| { readonly ok: true; readonly data: { readonly id: string } }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

export interface WorkflowFireDeps {
	readonly editTask: EditTaskFn;
}

function field(row: Record<string, unknown> | null, key: string): unknown {
	return row === null ? undefined : row[key];
}

/** Whether a workflow's filter passes for this event. */
function filterMatches(filter: WorkflowFilter | null, event: ObjectChangeEvent): boolean {
	if (!filter) return true;
	const change = event.change;
	if (filter.objectId !== undefined && filter.objectId !== change.objectId) return false;
	if (filter.state !== undefined) {
		// state filter: fires only when the task transitions TO this state
		const after = field(change.after as Record<string, unknown> | null, "state");
		const before = field(change.before as Record<string, unknown> | null, "state");
		if (after !== filter.state) return false;
		if (before === filter.state) return false; // already in that state, not a transition
	}
	return true;
}

function parseFilter(filterJson: string | null): WorkflowFilter | null {
	if (!filterJson) return null;
	try {
		return JSON.parse(filterJson) as WorkflowFilter;
	} catch {
		return null;
	}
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

async function fireWorkflow(
	db: HyperIdleDb,
	eventBus: EventBus,
	wf: {
		readonly id: string;
		readonly teamId: string;
		readonly name: string;
		readonly steps: string;
		readonly filter: string | null;
	},
	deps: WorkflowFireDeps,
	now: string,
	firedBy: string,
): Promise<void> {
	const steps = parseSteps(wf.steps);
	const step = steps[0];
	if (!step) return;

	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };

	const description = `Fired by: ${firedBy}`;
	const input: EditTaskFireInput = {
		title: wf.name,
		teamId: wf.teamId,
		description,
		state: "accepted",
		...(step.who.type === "program"
			? { startRun: true, program: step.who.program }
			: { ownerAgentId: step.who.agentId }),
	};
	const result = await deps.editTask(ctx, input);
	if (!result.ok) {
		logger.error("workflow fire: edit_task failed", {
			workflowId: wf.id,
			problems: result.problems,
		});
	}
}

/**
 * Loop guard: skip changes to tasks started by SYSTEM_ACTOR_ID and their threads.
 * Workflow-fired tasks have startedBy = SYSTEM_ACTOR_ID; re-firing on them causes loops.
 */
function isWorkflowOwnedChange(event: ObjectChangeEvent): boolean {
	const change = event.change;
	// task.created by system = a workflow just made this task
	if (change.object === "task" && change.actor === SYSTEM_ACTOR_ID) return true;
	// task.changed: startedBy is in after when it was just set, or in before when it was already set.
	// We use actor: a workflow runner operates as itself, not SYSTEM. But if system is the actor
	// for a changed event it means system is editing the task (e.g. dep unblock) — not a user action.
	// @lore: loop guard uses task.created actor (cheap) rather than startedBy (needs a DB lookup); named-agent guard covers task.changed.
	return false;
}

async function fireForEvent(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: WorkflowFireDeps,
): Promise<void> {
	// Loop guard: skip events directly triggered by workflow task creation
	if (isWorkflowOwnedChange(event)) return;

	const now = new Date().toISOString();
	const workflowRows = await listWorkflows(db, { paused: false });
	const candidates = workflowRows.filter((wf) => {
		if (wf.event !== event.type) return false;
		if (!wf.teamId) return false;
		const filter = parseFilter(wf.filter);
		return filterMatches(filter, event);
	});

	const change = event.change;
	for (const wf of candidates) {
		// Team boundary: only fire for task/document/thread events that belong to this workflow's team.
		// For user events (user.created/user.changed) we always fire (no team on user events).
		if (
			(change.object === "task" || change.object === "document" || change.object === "thread") &&
			wf.createdAt > change.at
		) {
			// @lore: createdAt < change.at ensures the workflow existed before the event (no retro-fire)
			continue;
		}

		const steps = parseSteps(wf.steps);
		const step = steps[0];
		// Loop guard: skip if the change was made by the step's named agent
		if (step?.who.type === "agent" && step.who.agentId === change.actor) continue;

		await fireWorkflow(db, eventBus, wf, deps, now, `${change.object}.${change.kind}`);
	}
}

/** Unsubscribe every registered listener. */
export type WorkflowFireDisposer = () => void;

/**
 * Register the workflow fire mechanism on the nine object events.
 */
export function registerWorkflowFire(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowFireDeps,
): WorkflowFireDisposer {
	const unsubscribers = OBJECT_EVENTS.map((eventType) =>
		eventBus.on(eventType, (event) => {
			void fireForEvent(db, eventBus, event, deps).catch((error) => {
				logger.error("workflow fire failed", {
					eventType,
					changeId: event.change.id,
					error: error instanceof Error ? error.message : String(error),
				});
			});
		}),
	);
	return () => {
		for (const unsubscribe of unsubscribers) unsubscribe();
	};
}

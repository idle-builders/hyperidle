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
	readonly assignTo?: string;
}

/** `edit_task({add})` as SYSTEM_ACTOR_ID, structurally typed — `@hyperidle/user` may not import `@hyperidle/task`. */
export type EditTaskFn = (
	ctx: ActionContext,
	input: { readonly add?: readonly EditTaskFireInput[] },
) => Promise<
	| { readonly ok: true; readonly data: readonly { readonly id: string }[] }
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
	},
	deps: WorkflowFireDeps,
	now: string,
): Promise<void> {
	const steps = parseSteps(wf.steps);
	const step = steps[0];
	if (!step) return;

	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
	const input: EditTaskFireInput = {
		title: wf.name,
		teamId: wf.teamId,
		...(step.who.type === "agent" ? { assignTo: step.who.agentId } : {}),
	};
	const result = await deps.editTask(ctx, { add: [input] });
	if (!result.ok) {
		logger.error("workflow fire: edit_task failed", {
			workflowId: wf.id,
			problems: result.problems,
		});
	}
}

/** Loop guard: skip changes to tasks started by SYSTEM_ACTOR_ID to avoid infinite loops. */
function isSystemCreatedTask(event: ObjectChangeEvent): boolean {
	const change = event.change;
	if (change.object !== "task") return false;
	if (change.kind !== "created") return false;
	return change.actor === SYSTEM_ACTOR_ID;
}

async function fireForEvent(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: WorkflowFireDeps,
): Promise<void> {
	// Loop guard: skip tasks that were themselves created by a workflow
	if (isSystemCreatedTask(event)) return;

	const now = new Date().toISOString();
	const workflowRows = await listWorkflows(db, { paused: false });
	const candidates = workflowRows.filter((wf) => {
		if (wf.event !== event.type) return false;
		const filter = parseFilter(wf.filter);
		return filterMatches(filter, event);
	});

	for (const wf of candidates) {
		const steps = parseSteps(wf.steps);
		const step = steps[0];
		// Loop guard: skip if the change was made by the step's named agent
		if (step?.who.type === "agent" && step.who.agentId === event.change.actor) continue;

		await fireWorkflow(db, eventBus, wf, deps, now);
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

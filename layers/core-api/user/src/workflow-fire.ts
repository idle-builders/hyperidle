import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { Problem, WorkflowFilter } from "@hyperidle/domain-model";
import { OBJECT_EVENTS, SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import type { ActionContext, SearchDocumentsRunFn } from "./action-types.js";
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

/** `search_tasks` narrowed to what workflow fire needs: team boundary + loop guard. */
export type SearchTasksFireFn = (
	ctx: ActionContext,
	input: { readonly ids?: readonly string[]; readonly threadId?: string },
) => Promise<
	| {
			readonly ok: true;
			readonly data: readonly {
				readonly id: string;
				readonly teamId: string;
				readonly startedBy: string | null;
			}[];
	  }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

export interface WorkflowFireDeps {
	readonly editTask: EditTaskFn;
	readonly searchTasks: SearchTasksFireFn;
	readonly searchDocuments: SearchDocumentsRunFn;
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

/**
 * Returns the teamId that owns the changed object, or null for user events
 * (which have no team boundary — a user event fires all teams' workflows).
 */
async function objectTeamId(
	db: HyperIdleDb,
	eventBus: EventBus,
	change: ObjectChangeEvent["change"],
	deps: WorkflowFireDeps,
	now: string,
): Promise<string | null> {
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
	if (change.object === "task") {
		const result = await deps.searchTasks(ctx, { ids: [change.objectId] });
		return result.ok ? (result.data[0]?.teamId ?? null) : null;
	}
	if (change.object === "document") {
		const result = await deps.searchDocuments(ctx, { ids: [change.objectId] });
		const doc = result.ok ? result.data[0] : undefined;
		return doc?.scopeKind === "team" ? (doc.scopeId ?? null) : null;
	}
	if (change.object === "thread") {
		// @lore: threads have no direct teamId — find via their host task (searchTasks threadId filter)
		const result = await deps.searchTasks(ctx, { threadId: change.objectId });
		return result.ok ? (result.data[0]?.teamId ?? null) : null;
	}
	// user events have no team boundary
	return null;
}

/**
 * For task/thread change events: look up the task's startedBy to detect workflow-fired tasks.
 * Returns null for other event types.
 */
async function changedTaskStartedBy(
	db: HyperIdleDb,
	eventBus: EventBus,
	change: ObjectChangeEvent["change"],
	deps: WorkflowFireDeps,
	now: string,
): Promise<string | null> {
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
	if (change.object === "task") {
		const result = await deps.searchTasks(ctx, { ids: [change.objectId] });
		return result.ok ? (result.data[0]?.startedBy ?? null) : null;
	}
	if (change.object === "thread") {
		const result = await deps.searchTasks(ctx, { threadId: change.objectId });
		return result.ok ? (result.data[0]?.startedBy ?? null) : null;
	}
	return null;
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

	// Look up the prompt document for description and sourceDocumentId
	const docsResult = await deps.searchDocuments(ctx, {
		parent: { kind: "workflow", id: wf.id },
		slot: "prompt",
	});
	const promptDoc = docsResult.ok ? docsResult.data[0] : undefined;
	const description = promptDoc
		? `${promptDoc.body}\n\nFired by: ${firedBy}`
		: `Fired by: ${firedBy}`;

	const input: EditTaskFireInput = {
		title: wf.name,
		teamId: wf.teamId,
		description,
		sourceDocumentId: promptDoc?.id,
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

async function fireForEvent(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: WorkflowFireDeps,
): Promise<void> {
	const now = new Date().toISOString();
	const change = event.change;

	// Loop guard: task.created by SYSTEM_ACTOR_ID = a workflow just made this task
	if (change.object === "task" && change.kind === "created" && change.actor === SYSTEM_ACTOR_ID)
		return;

	// Loop guard: skip task/thread changes where the task was started by a workflow (startedBy=SYSTEM_ACTOR_ID)
	// @lore: DB lookup (not actor check) is authoritative — a program run acts as itself, not SYSTEM_ACTOR_ID
	const startedBy = await changedTaskStartedBy(db, eventBus, change, deps, now);
	if (startedBy === SYSTEM_ACTOR_ID) return;

	// Resolve the team for the changed object; null = user event (no team boundary)
	const teamId = await objectTeamId(db, eventBus, change, deps, now);

	const workflowRows = await listWorkflows(db, { paused: false });
	const candidates = workflowRows.filter((wf) => {
		if (wf.event !== event.type) return false;
		if (!wf.teamId) return false;
		// @lore: workflow must exist before the event it fires on (no retro-fire)
		if (wf.createdAt > change.at) return false;
		// Team boundary: only fire for the workflow's own team
		if (teamId !== null && teamId !== wf.teamId) return false;
		const filter = parseFilter(wf.filter);
		return filterMatches(filter, event);
	});

	for (const wf of candidates) {
		const steps = parseSteps(wf.steps);
		const step = steps[0];
		// Loop guard: skip if the change was made by the step's named agent
		if (step?.who.type === "agent" && step.who.agentId === change.actor) continue;

		await fireWorkflow(
			db,
			eventBus,
			wf,
			deps,
			now,
			`${change.object}.${change.kind} on ${change.object} ${change.objectId}`,
		);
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

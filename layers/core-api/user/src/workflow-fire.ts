import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { Problem, WorkflowFilter } from "@hyperidle/domain-model";
import { OBJECT_EVENTS, SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import type { ActionContext, SearchDocumentsRunFn } from "./action-types.js";
import type { SearchThreadsReachFn } from "./follow-fire.js";
import { findUser } from "./user-store.js";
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
	readonly searchThreads: SearchThreadsReachFn;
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

/** The teams a change belongs to: some, every one (company-wide), or none a team can see. */
type Reach = ReadonlySet<string> | "all";

/**
 * Which teams' workflows may see this change. A private one (a direct thread, a
 * person's own document) belongs to no team, so no workflow sees it.
 */
async function changeReach(
	db: HyperIdleDb,
	eventBus: EventBus,
	change: ObjectChangeEvent["change"],
	deps: WorkflowFireDeps,
	now: string,
): Promise<Reach> {
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
	const none: Reach = new Set();
	const documentReach = async (id: string): Promise<Reach> => {
		const result = await deps.searchDocuments(ctx, { ids: [id] });
		const doc = result.ok ? result.data[0] : undefined;
		if (doc?.scopeKind === "factory") return "all";
		return doc?.scopeKind === "team" && doc.scopeId ? new Set([doc.scopeId]) : none;
	};
	if (change.object === "task") {
		const result = await deps.searchTasks(ctx, { ids: [change.objectId] });
		const teamId = result.ok ? result.data[0]?.teamId : undefined;
		return teamId ? new Set([teamId]) : none;
	}
	if (change.object === "document") return documentReach(change.objectId);
	if (change.object === "thread") {
		const onTask = await deps.searchTasks(ctx, { threadId: change.objectId });
		const taskTeam = onTask.ok ? onTask.data[0]?.teamId : undefined;
		if (taskTeam) return new Set([taskTeam]);
		const found = await deps.searchThreads(ctx, { ids: [change.objectId] });
		const thread = found.ok ? found.data[0] : undefined;
		if (thread?.hostKind === "team") return new Set([thread.hostId]);
		if (thread?.hostKind === "factory") return "all";
		if (thread?.hostKind === "document") return documentReach(thread.hostId);
		return none;
	}
	// change.object === "user": the teams the person or agent is in; in none means company-wide.
	const user = await findUser(db, { id: change.objectId });
	if (!user) return none;
	return user.teamIds.length > 0 ? new Set(user.teamIds) : "all";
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

	// Loop guard: a workflow's task and its thread are created by SYSTEM_ACTOR_ID, before the
	// task row can be looked up from its thread.
	if (
		(change.object === "task" || change.object === "thread") &&
		change.kind === "created" &&
		change.actor === SYSTEM_ACTOR_ID
	)
		return;

	// Loop guard: skip task/thread changes where the task was started by a workflow (startedBy=SYSTEM_ACTOR_ID)
	// @lore: DB lookup (not actor check) is authoritative — a program run acts as itself, not SYSTEM_ACTOR_ID
	const startedBy = await changedTaskStartedBy(db, eventBus, change, deps, now);
	if (startedBy === SYSTEM_ACTOR_ID) return;

	const reach = await changeReach(db, eventBus, change, deps, now);
	if (reach !== "all" && reach.size === 0) return;

	const workflowRows = await listWorkflows(db, { paused: false });
	const candidates = workflowRows.filter((wf) => {
		if (wf.event !== event.type) return false;
		if (!wf.teamId) return false;
		// @lore: workflow must exist before the event it fires on (no retro-fire)
		if (wf.createdAt > change.at) return false;
		// Team boundary: only fire for a change the workflow's own team can see
		if (reach !== "all" && !reach.has(wf.teamId)) return false;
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

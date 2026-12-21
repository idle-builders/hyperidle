import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { Problem, StepWho, WorkflowFilter } from "@hyperidle/domain-model";
import { OBJECT_EVENTS, SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import { PendingWork } from "@hyperidle/event-bus";
import type { ActionContext, SearchDocumentsRunFn } from "./action-types.js";
import { findUser } from "./user-store.js";
import {
	listLiveStepsOn,
	listSteps,
	type Workflow,
	type WorkflowStepRow,
} from "./workflows-store.js";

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
	readonly workflowId?: string;
	readonly workflowStepId?: string;
}

/** `edit_task` as SYSTEM_ACTOR_ID, structurally typed — `@hyperidle/user` may not import `@hyperidle/task`. */
export type EditTaskFn = (
	ctx: ActionContext,
	input: EditTaskFireInput,
) => Promise<
	| { readonly ok: true; readonly data: { readonly task: { readonly id: string } } }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

/** `search_tasks` narrowed to what workflow fire needs: team boundary, loop guard, step chaining. */
export type SearchTasksFireFn = (
	ctx: ActionContext,
	input: {
		readonly ids?: readonly string[];
		readonly threadId?: string;
		readonly ownerAgentId?: string;
	},
) => Promise<
	| {
			readonly ok: true;
			readonly data: readonly {
				readonly id: string;
				readonly teamId: string;
				readonly state: string;
				readonly createdAt: string;
				readonly updatedAt: string;
				readonly startedBy: string | null;
				readonly workflowStepId: string | null;
				readonly workflowId: string | null;
			}[];
	  }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

export interface WorkflowFireDeps {
	readonly editTask: EditTaskFn;
	readonly searchTasks: SearchTasksFireFn;
	threadHost(
		db: HyperIdleDb,
		id: string,
	): Promise<{ hostKind: string; hostId: string } | undefined>;
	readonly searchDocuments: SearchDocumentsRunFn;
	/** Tell a person a step's task is theirs, in the task's own conversation. */
	readonly askPerson: (ctx: ActionContext, taskId: string, userId: string) => Promise<void>;
}

function field(row: Record<string, unknown> | null, key: string): unknown {
	return row === null ? undefined : row[key];
}

/** Whether a step's filter passes for this event; `madeBy` is the step that made the changed task. */
function filterMatches(
	filter: WorkflowFilter | null,
	event: ObjectChangeEvent,
	madeBy: string | null,
): boolean {
	if (!filter) return true;
	const change = event.change;
	if (filter.objectId !== undefined && filter.objectId !== change.objectId) return false;
	if (filter.step !== undefined && filter.step !== madeBy) return false;
	if (filter.state !== undefined) {
		// state filter: fires only when the task transitions TO this state
		const after = field(change.after as Record<string, unknown> | null, "state");
		const before = field(change.before as Record<string, unknown> | null, "state");
		if (after !== filter.state) return false;
		if (before === filter.state) return false;
	}
	return true;
}

function parseJson<T>(json: string | null): T | null {
	if (!json) return null;
	try {
		return JSON.parse(json) as T;
	} catch {
		return null;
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
	taskTeamId: string | undefined,
): Promise<Reach> {
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };
	const none: Reach = new Set();
	const documentReach = async (id: string): Promise<Reach> => {
		const result = await deps.searchDocuments(ctx, { ids: [id] });
		const doc = result.ok ? result.data[0] : undefined;
		if (doc?.scopeKind === "factory") return "all";
		return doc?.scopeKind === "team" && doc.scopeId ? new Set([doc.scopeId]) : none;
	};
	if (change.object === "task") return taskTeamId ? new Set([taskTeamId]) : none;
	if (change.object === "document") return documentReach(change.objectId);
	if (change.object === "thread") {
		const thread = await deps.threadHost(db, change.objectId);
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

/** The task a change is about, for a task or its thread: who started it and which step made it. */
async function changedTask(
	ctx: ActionContext,
	change: ObjectChangeEvent["change"],
	deps: WorkflowFireDeps,
) {
	if (change.object !== "task" && change.object !== "thread") return undefined;
	const result = await deps.searchTasks(
		ctx,
		change.object === "task" ? { ids: [change.objectId] } : { threadId: change.objectId },
	);
	if (!result.ok) return undefined;
	return change.object === "task"
		? result.data[0]
		: result.data.find((task) => task.workflowId !== null || task.startedBy === SYSTEM_ACTOR_ID);
}

/**
 * Fire one step: a new task in the workflow's team, its prompt as the description and what fired
 * it below, for the step's who — a program's fresh run, a named agent, or a person told in its
 * conversation. The task remembers the workflow and the step, for the steps chained after it.
 */
export async function fireStep(
	ctx: ActionContext,
	workflow: Workflow,
	step: WorkflowStepRow,
	deps: Pick<WorkflowFireDeps, "editTask" | "searchDocuments" | "askPerson">,
	firedBy: string,
): Promise<{ ok: true } | { ok: false; problems: readonly Problem[] }> {
	const who = parseJson<StepWho>(step.who);
	if (!who) return { ok: false, problems: [{ code: "bad_step", message: "The step has no who." }] };
	const docs = await deps.searchDocuments(
		{ ...ctx, internal: true },
		{ parent: { kind: "workflow", id: step.id }, slot: "prompt" },
	);
	const prompt = docs.ok ? docs.data[0] : undefined;
	const steps = await listSteps(ctx.db, [workflow.id]);
	const n = steps.findIndex((s) => s.id === step.id) + 1;
	const where = `Workflow "${workflow.name}", step ${n} of ${steps.length}. Fired by: ${firedBy}`;
	const result = await deps.editTask(ctx, {
		title: steps.length > 1 ? `${workflow.name} · step ${n}` : workflow.name,
		teamId: workflow.teamId,
		description: prompt?.body ? `${prompt.body}\n\n${where}` : where,
		...(prompt ? { sourceDocumentId: prompt.id } : {}),
		state: "accepted",
		workflowId: workflow.id,
		workflowStepId: step.id,
		...(who.type === "program"
			? { startRun: true, program: who.program }
			: who.type === "agent"
				? { ownerAgentId: who.agentId }
				: {}),
	});
	if (!result.ok) {
		logger.error("workflow step: edit_task failed", { stepId: step.id, problems: result.problems });
		return result;
	}
	if (who.type === "person") await deps.askPerson(ctx, result.data.task.id, who.userId);
	return { ok: true };
}

async function fireForEvent(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: WorkflowFireDeps,
): Promise<void> {
	const now = new Date().toISOString();
	const change = event.change;
	const ctx: ActionContext = { actor: SYSTEM_ACTOR_ID, db, eventBus, now, internal: true };

	const listening = await listLiveStepsOn(db, event.type);
	if (listening.length === 0) return;

	// A workflow's task and its thread are created by SYSTEM_ACTOR_ID before the task row can be
	// looked up from its thread: such a creation never fires anything.
	if (
		(change.object === "task" || change.object === "thread") &&
		change.kind === "created" &&
		change.actor === SYSTEM_ACTOR_ID
	)
		return;
	// @lore: DB lookup (not actor check) is authoritative — a program run acts as itself, not SYSTEM_ACTOR_ID
	const task = await changedTask(ctx, change, deps);
	const madeBy = task?.workflowStepId ?? null;
	const reach = await changeReach(db, eventBus, change, deps, now, task?.teamId);
	// A worker can finish before this asynchronous listener looks up their task.
	const held = await deps.searchTasks(ctx, { ownerAgentId: change.actor });
	const busyIn = new Set(
		held.ok
			? held.data
					.filter(
						(x) =>
							x.workflowId &&
							x.createdAt <= change.at &&
							((x.state !== "done" && x.state !== "killed") || x.updatedAt >= change.at),
					)
					.map((x) => x.workflowId)
			: [],
	);

	for (const { step, workflow } of listening) {
		if (step.createdAt >= change.at) continue;
		if (reach !== "all" && !reach.has(workflow.teamId)) continue;
		const filter = parseJson<WorkflowFilter>(step.filter);
		if (!filterMatches(filter, event, madeBy)) continue;
		if (filter?.step !== undefined) {
			if (task?.workflowId !== workflow.id) continue;
		} else {
			if (task?.workflowId || task?.startedBy === SYSTEM_ACTOR_ID) continue;
			if (busyIn.has(workflow.id)) continue;
			const who = parseJson<StepWho>(step.who);
			if (who?.type === "agent" && who.agentId === change.actor) continue;
		}
		await fireStep(
			ctx,
			workflow,
			step,
			deps,
			`${change.object}.${change.kind} on ${change.object} ${change.objectId}`,
		);
	}
}

/** Unsubscribe every registered listener. */
export type WorkflowFireDisposer = () => Promise<void>;

/**
 * Register the workflow fire mechanism on the nine object events.
 */
export function registerWorkflowFire(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: WorkflowFireDeps,
): WorkflowFireDisposer {
	const pending = new PendingWork();
	const unsubscribers = OBJECT_EVENTS.map((eventType) =>
		eventBus.on(eventType, (event) => {
			pending.track(
				fireForEvent(db, eventBus, event, deps).catch((error) => {
					logger.error("workflow fire failed", {
						eventType,
						changeId: event.change.id,
						error: error instanceof Error ? error.message : String(error),
					});
				}),
			);
		}),
	);
	return () => {
		for (const unsubscribe of unsubscribers) unsubscribe();
		return pending.drain();
	};
}

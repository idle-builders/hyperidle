/**
 * `search_workflows` / `edit_workflow` — the user module's workflow action list.
 * Declared in `framework/domain-model/src/actions/workflow.ts`.
 */
import type { NewWorkflow, WriteExecutor } from "@hyperidle/db";
import {
	type EditWorkflowInput,
	editWorkflow as editWorkflowDeclaration,
	type Problem,
	RUN_PROGRAMS,
	type SearchWorkflowsInput,
	type Step,
	searchWorkflows as searchWorkflowsDeclaration,
	type WorkflowView,
} from "@hyperidle/domain-model";
import type {
	Action,
	ActionContext,
	EditDocumentRunFn,
	SearchDocumentsRunFn,
} from "./action-types.js";
import { nextCronMatch, parseCron } from "./cron.js";
import { isRunnableAgent } from "./runnable-agent.js";
import { findUser } from "./user-store.js";
import {
	deleteWorkflow,
	getWorkflow,
	insertWorkflow,
	listWorkflows,
	updateWorkflow,
} from "./workflows-store.js";

export interface WorkflowActionsDeps {
	readonly editDocument: EditDocumentRunFn;
	readonly searchDocuments: SearchDocumentsRunFn;
	readonly hasUnfinishedWorkflowTasks: (
		exec: WriteExecutor,
		workflowId: string,
	) => Promise<boolean>;
	readonly onPluginPartEdited: (
		exec: WriteExecutor,
		kind: "agent" | "workflow",
		entityId: string,
		actor: string,
		at: string,
	) => Promise<void>;
}

type Result<T> = { ok: true; data: T } | { ok: false; problems: Problem[] };

function problem(code: string, message: string, path?: string): Result<never> {
	return { ok: false, problems: [{ code, message, ...(path ? { path } : {}) }] };
}

function nextRunAtFor(schedule: string, now: string): string | null {
	try {
		return nextCronMatch(parseCron(schedule), new Date(now)).toISOString();
	} catch {
		return null;
	}
}

function validateCron(schedule: string): string | null {
	try {
		parseCron(schedule);
		return null;
	} catch (err) {
		return err instanceof Error ? err.message : "Invalid cron expression";
	}
}

/** Reject a state filter on non-task events (state only makes sense for task.created/task.changed). */
function validateFilter(
	filter: { objectId?: string; state?: string } | undefined,
	event: string | undefined,
): string | null {
	if (!event && (filter?.objectId || filter?.state)) {
		return "Only an event trigger can have a filter.";
	}
	if (!filter?.state) return null;
	const taskEvents = new Set(["task.created", "task.changed"]);
	if (!(event && taskEvents.has(event))) {
		return "A state filter is only valid with task.created or task.changed events.";
	}
	return null;
}

function toView(
	row: Omit<NewWorkflow, "steps"> & { steps: string; id: string },
	documentId?: string | null,
): WorkflowView {
	let steps: WorkflowView["steps"] = [];
	try {
		steps = JSON.parse(row.steps) as WorkflowView["steps"];
	} catch {
		steps = [];
	}
	let filter: WorkflowView["filter"] = null;
	if (row.filter) {
		try {
			filter = JSON.parse(row.filter) as WorkflowView["filter"];
		} catch {
			filter = null;
		}
	}
	return {
		id: row.id,
		teamId: row.teamId,
		name: row.name,
		event: (row.event as WorkflowView["event"]) ?? null,
		filter,
		schedule: row.schedule ?? null,
		paused: row.paused ?? false,
		nextRunAt: row.nextRunAt ?? null,
		steps,
		documentId: documentId ?? null,
	};
}

/** Check whether the actor is in the given team (or is an org-wide user in no team). */
async function actorInTeam(ctx: ActionContext, teamId: string): Promise<boolean> {
	if (ctx.internal) return true; // system calls bypass team check
	const actor = await findUser(ctx.db, { id: ctx.actor });
	if (!actor) return false;
	if (actor.teamIds.length === 0) return true; // org-wide user reaches all teams
	return actor.teamIds.includes(teamId);
}

async function searchWorkflowsRun(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	input: SearchWorkflowsInput,
): Promise<Result<WorkflowView[]>> {
	const rows = await listWorkflows(ctx.db, {
		ids: input.ids,
		...(input.teamIds?.length ? { teamIds: input.teamIds } : {}),
		agentId: input.agentId,
	});
	// Non-internal calls: only return workflows in teams the caller belongs to
	let seen = rows;
	if (!ctx.internal) {
		const actor = await findUser(ctx.db, { id: ctx.actor });
		const callerTeamIds = actor?.teamIds ?? [];
		if (callerTeamIds.length > 0) {
			seen = rows.filter((r) => r.teamId !== null && callerTeamIds.includes(r.teamId));
		}
	}
	const prompts = await promptDocIds(
		ctx,
		deps,
		seen.map((r) => r.id),
	);
	return { ok: true, data: seen.map((r) => toView(r, prompts.get(r.id))) };
}

/** Each workflow's prompt document, in one lookup. */
async function promptDocIds(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	workflowIds: readonly string[],
): Promise<ReadonlyMap<string, string>> {
	if (workflowIds.length === 0) return new Map();
	const found = await deps.searchDocuments(
		{ ...ctx, internal: true },
		{ parent: { kind: "workflow", ids: [...workflowIds] }, slot: "prompt" },
	);
	if (!found.ok) return new Map();
	return new Map(found.data.flatMap((d) => (d.parentId ? [[d.parentId, d.id] as const] : [])));
}

async function savePromptDoc(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	workflowId: string,
	teamId: string,
	name: string,
	promptBody: string,
): Promise<string | null> {
	// @lore: internal: true is required — edit_document blocks workflow parentKind from external callers
	const internalCtx: ActionContext = { ...ctx, internal: true };
	const result = await deps.editDocument(internalCtx, {
		title: name,
		body: promptBody,
		format: "markdown",
		status: "active",
		slot: "prompt",
		parent: { kind: "workflow", id: workflowId },
		scopeKind: "team",
		scopeId: teamId,
	});
	return result.ok ? result.data.document.id : null;
}

async function updatePromptDoc(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	workflowId: string,
	newBody: string,
): Promise<string | null> {
	const internalCtx: ActionContext = { ...ctx, internal: true };
	// Find existing prompt doc
	const searchResult = await deps.searchDocuments(internalCtx, {
		parent: { kind: "workflow", id: workflowId },
		slot: "prompt",
	});
	const existing = searchResult.ok ? searchResult.data[0] : undefined;
	if (!existing) return null;
	const updateResult = await deps.editDocument(internalCtx, {
		id: existing.id,
		body: newBody,
	});
	return updateResult.ok ? updateResult.data.document.id : null;
}

/** Every step's who exists: a known program, a runnable agent, a person. */
async function stepsProblem(
	ctx: ActionContext,
	steps: readonly Step[],
): Promise<Result<never> | undefined> {
	for (const step of steps) {
		const who = step.who;
		if (who.type === "program") {
			const known = Object.keys(RUN_PROGRAMS) as string[];
			if (!known.includes(who.program)) {
				return problem(
					"unknown_program",
					`Unknown program '${who.program}'. Valid: ${known.join(", ")}.`,
					"steps",
				);
			}
			continue;
		}
		const id = who.type === "agent" ? who.agentId : who.userId;
		const user = await findUser(ctx.db, { id });
		if (!user) return problem("who_not_found", `No one with id '${id}'.`, "steps");
		if (who.type === "person" && user.kind !== "human") {
			return problem("not_a_person", `'${user.name}' is not a person.`, "steps");
		}
		if (who.type === "agent" && !isRunnableAgent(user)) {
			return problem("agent_not_runnable", `Agent '${user.name}' is not runnable.`, "steps");
		}
	}
	// A review needs someone other than the work it reviews: no one may decide their own card.
	for (const [i, step] of steps.entries()) {
		if (!step.review || step.who.type !== "agent") continue;
		let work = i;
		while (work > 0 && steps[work]?.review) work -= 1;
		const worker = steps[work]?.who;
		if (worker?.type === "agent" && worker.agentId === step.who.agentId) {
			return problem("review_own_work", "An agent cannot review its own step.", "steps");
		}
	}
	return undefined;
}

async function editWorkflowRun(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	input: EditWorkflowInput,
): Promise<Result<WorkflowView[]>> {
	const now = ctx.now;
	const results: WorkflowView[] = [];

	for (const add of input.add ?? []) {
		if (add.event !== undefined && add.schedule !== undefined) {
			return problem(
				"trigger_exclusive",
				"A workflow fires on exactly one of event or schedule.",
				"add",
			);
		}
		// Team boundary check
		if (!(await actorInTeam(ctx, add.teamId))) {
			return problem("forbidden", "You are not in this team.", "teamId");
		}
		// Schedule validation
		if (add.schedule !== undefined) {
			const cronErr = validateCron(add.schedule);
			if (cronErr) return problem("invalid_schedule", cronErr, "schedule");
		}
		// Filter validation: state only with task events
		const filterErr = validateFilter(add.filter, add.event);
		if (filterErr) return problem("invalid_filter", filterErr, "filter");
		const stepErr = await stepsProblem(ctx, add.steps);
		if (stepErr) return stepErr;

		const id = crypto.randomUUID();
		const nextRunAt = add.schedule ? nextRunAtFor(add.schedule, now) : null;
		const row: NewWorkflow = {
			id,
			teamId: add.teamId,
			name: add.name,
			event: add.event ?? null,
			filter: add.filter ? JSON.stringify(add.filter) : null,
			schedule: add.schedule ?? null,
			paused: add.paused ?? false,
			nextRunAt,
			steps: JSON.stringify(add.steps),
			createdAt: now,
			updatedAt: now,
		};
		await insertWorkflow(ctx.db, row);

		// Save prompt doc if provided
		let documentId: string | null = null;
		if (add.prompt != null) {
			documentId = await savePromptDoc(ctx, deps, id, add.teamId, add.name, add.prompt);
		}
		results.push(toView({ ...row, steps: row.steps as string }, documentId));
	}

	for (const change of input.change ?? []) {
		const existing = await getWorkflow(ctx.db, change.id);
		if (!existing) {
			return problem("not_found", `No workflow '${change.id}'.`, "change");
		}
		// Team boundary check for edit
		if (!(await actorInTeam(ctx, existing.teamId))) {
			return problem("forbidden", "You are not in this team.", "change");
		}
		if (change.event && change.schedule) {
			return problem(
				"trigger_exclusive",
				"A workflow fires on exactly one of event or schedule.",
				"change",
			);
		}
		if (change.schedule) {
			const cronErr = validateCron(change.schedule);
			if (cronErr) return problem("invalid_schedule", cronErr, "schedule");
		}
		if (change.filter || change.event) {
			const eventForFilter = change.schedule
				? undefined
				: ((change.event === undefined ? existing.event : change.event) ?? undefined);
			// `filter: null` clears it; only a missing filter keeps the old one.
			const filter = change.filter !== undefined ? change.filter : toView(existing).filter;
			if (
				change.filter === undefined &&
				filter?.objectId &&
				change.event?.split(".")[0] !== existing.event?.split(".")[0]
			) {
				return problem(
					"invalid_filter",
					"Set a new filter when changing the event's object type.",
					"filter",
				);
			}
			const filterErr = validateFilter(filter ?? undefined, eventForFilter ?? undefined);
			if (filterErr) return problem("invalid_filter", filterErr, "filter");
		}
		if (change.steps !== undefined) {
			const stepErr = await stepsProblem(ctx, change.steps);
			if (stepErr) return stepErr;
			// A running task holds a step number: removing a step or flipping work and review under it
			// would move it to a different step.
			const before = toView(existing).steps;
			const reshaped =
				change.steps.length < before.length ||
				before.some((s, i) => Boolean(s.review) !== Boolean(change.steps?.[i]?.review));
			if (reshaped && (await deps.hasUnfinishedWorkflowTasks(ctx.db, existing.id)))
				return problem(
					"workflow_in_use",
					"Tasks are still going through this workflow. Finish them before removing a step or changing whether a step reviews.",
					"steps",
				);
		}
		const patch: Parameters<typeof updateWorkflow>[2] = { updatedAt: now };
		if (change.name !== undefined) patch.name = change.name;
		if (change.paused !== undefined) patch.paused = change.paused;
		if (change.steps !== undefined) patch.steps = JSON.stringify(change.steps);
		if (change.filter !== undefined)
			patch.filter = change.filter ? JSON.stringify(change.filter) : null;
		if (change.event !== undefined) {
			patch.event = change.event;
			if (change.event === null) patch.filter = null;
			else {
				patch.schedule = null;
				patch.nextRunAt = null;
			}
		}
		if (change.schedule !== undefined) {
			patch.schedule = change.schedule;
			patch.nextRunAt = change.schedule ? nextRunAtFor(change.schedule, now) : null;
			if (change.schedule) {
				patch.event = null;
				patch.filter = null;
			}
		}
		await updateWorkflow(ctx.db, change.id, patch);
		await deps.onPluginPartEdited(ctx.db, "workflow", change.id, ctx.actor, now);

		// Update or create prompt doc if provided
		let documentId: string | null = null;
		if (change.prompt != null) {
			documentId = await updatePromptDoc(ctx, deps, change.id, change.prompt);
			if (!documentId) {
				// No existing doc — create one
				documentId = await savePromptDoc(
					ctx,
					deps,
					change.id,
					existing.teamId,
					existing.name,
					change.prompt,
				);
			}
		}
		const updated = await getWorkflow(ctx.db, change.id);
		if (updated)
			results.push(
				toView(updated, documentId ?? (await promptDocIds(ctx, deps, [change.id])).get(change.id)),
			);
	}

	for (const removeId of input.remove ?? []) {
		const existing = await getWorkflow(ctx.db, removeId);
		if (!existing) return problem("not_found", `No workflow '${removeId}'.`, "remove");
		if (!(await actorInTeam(ctx, existing.teamId))) {
			return problem("forbidden", "You are not in this team.", "remove");
		}
		if (await deps.hasUnfinishedWorkflowTasks(ctx.db, removeId))
			return problem(
				"workflow_in_use",
				"Tasks are still going through this workflow. Finish them before removing it.",
				"remove",
			);
		await deleteWorkflow(ctx.db, removeId);
	}

	return { ok: true, data: results };
}

export function createWorkflowActions(deps: WorkflowActionsDeps): readonly Action[] {
	const run = (ctx: ActionContext, input: EditWorkflowInput) => editWorkflowRun(ctx, deps, input);
	return [
		{
			declaration: searchWorkflowsDeclaration,
			run: (ctx: ActionContext, input: SearchWorkflowsInput) =>
				searchWorkflowsRun(ctx, deps, input),
		} as Action,
		{ declaration: editWorkflowDeclaration, run } as Action,
	];
}

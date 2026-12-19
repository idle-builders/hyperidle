/**
 * `search_workflows` / `edit_workflow` — the user module's workflow action list.
 * Declared in `framework/domain-model/src/actions/workflow.ts`.
 */
import type { NewWorkflowStep, WriteExecutor } from "@hyperidle/db";
import {
	type EditWorkflowInput,
	editWorkflow as editWorkflowDeclaration,
	type Problem,
	RUN_PROGRAMS,
	type SearchWorkflowsInput,
	type StepInput,
	type StepWho,
	searchWorkflows as searchWorkflowsDeclaration,
	type WorkflowFilter,
	type WorkflowStepView,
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
	getStep,
	getWorkflow,
	insertWorkflow,
	listSteps,
	listWorkflows,
	replaceSteps,
	updateWorkflow,
	type Workflow,
	type WorkflowStepRow,
} from "./workflows-store.js";

export interface WorkflowActionsDeps {
	readonly editDocument: EditDocumentRunFn;
	readonly searchDocuments: SearchDocumentsRunFn;
	readonly onPluginPartEdited: (
		exec: WriteExecutor,
		kind: "agent" | "workflow",
		entityId: string,
		actor: string,
		at: string,
	) => Promise<void>;
	/** Fire one step now, as its trigger would. */
	readonly runStep: (
		ctx: ActionContext,
		workflow: Workflow,
		step: WorkflowStepRow,
	) => Promise<Result<void>>;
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

function parseJson<T>(json: string | null): T | null {
	if (!json) return null;
	try {
		return JSON.parse(json) as T;
	} catch {
		return null;
	}
}

/** A step's trigger and who are sound, and a `step` filter names a step of the same workflow. */
async function stepProblem(
	ctx: ActionContext,
	step: StepInput,
	stepIds: ReadonlySet<string>,
	i: number,
): Promise<Result<never> | null> {
	const path = `steps.${i}`;
	if (step.event !== undefined && step.schedule !== undefined)
		return problem("trigger_exclusive", "A step starts on an event or a schedule, not both.", path);
	if (step.schedule !== undefined) {
		try {
			parseCron(step.schedule);
		} catch (err) {
			return problem("invalid_schedule", err instanceof Error ? err.message : "Bad schedule", path);
		}
	}
	const f = step.filter;
	if (f && !step.event)
		return problem("invalid_filter", "Only an event trigger has a filter.", path);
	if (f?.state && step.event !== "task.created" && step.event !== "task.changed")
		return problem("invalid_filter", "A state filter needs a task event.", path);
	if (f?.step !== undefined) {
		if (step.event !== "task.changed")
			return problem("invalid_filter", "A step filter needs task.changed.", path);
		if (!stepIds.has(f.step))
			return problem("invalid_filter", "A step filter names a step of this workflow.", path);
	}
	return await whoProblem(ctx, step.who, path);
}

async function whoProblem(
	ctx: ActionContext,
	who: StepWho,
	path: string,
): Promise<Result<never> | null> {
	if (who.type === "program") {
		const known = Object.keys(RUN_PROGRAMS);
		return known.includes(who.program)
			? null
			: problem("unknown_program", `Unknown program '${who.program}'.`, path);
	}
	const id = who.type === "agent" ? who.agentId : who.userId;
	const user = await findUser(ctx.db, { id });
	if (!user) return problem("who_not_found", `No one with id '${id}'.`, path);
	if (who.type === "person" && user.kind !== "human")
		return problem("not_a_person", `'${user.name}' is not a person.`, path);
	if (who.type === "agent" && !isRunnableAgent(user))
		return problem("agent_not_runnable", `Agent '${user.name}' is not runnable.`, path);
	return null;
}

/** Check whether the actor is in the given team (or is an org-wide user in no team). */
async function actorInTeam(ctx: ActionContext, teamId: string): Promise<boolean> {
	if (ctx.internal) return true;
	const actor = await findUser(ctx.db, { id: ctx.actor });
	if (!actor) return false;
	if (actor.teamIds.length === 0) return true;
	return actor.teamIds.includes(teamId);
}

/** Each step's prompt document, by step id. */
async function promptsOf(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	stepIds: readonly string[],
): Promise<ReadonlyMap<string, { id: string; body: string }>> {
	if (stepIds.length === 0) return new Map();
	const found = await deps.searchDocuments(
		{ ...ctx, internal: true },
		{ parent: { kind: "workflow", ids: [...stepIds] }, slot: "prompt" },
	);
	if (!found.ok) return new Map();
	return new Map(
		found.data.flatMap((d) =>
			d.parentId ? [[d.parentId, { id: d.id, body: d.body }] as const] : [],
		),
	);
}

/** Read workflows with their steps and prompts. */
async function views(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	rows: readonly Workflow[],
): Promise<WorkflowView[]> {
	const steps = await listSteps(
		ctx.db,
		rows.map((r) => r.id),
	);
	const prompts = await promptsOf(
		ctx,
		deps,
		steps.map((s) => s.id),
	);
	return rows.map((w) => ({
		id: w.id,
		teamId: w.teamId,
		name: w.name,
		paused: w.paused,
		steps: steps
			.filter((s) => s.workflowId === w.id)
			.map(
				(s): WorkflowStepView => ({
					id: s.id,
					who: parseJson<StepWho>(s.who) ?? { type: "program", program: "claude" },
					event: (s.event as WorkflowStepView["event"]) ?? null,
					filter: parseJson<WorkflowFilter>(s.filter),
					schedule: s.schedule,
					nextRunAt: s.nextRunAt,
					prompt: prompts.get(s.id)?.body ?? "",
					documentId: prompts.get(s.id)?.id ?? null,
				}),
			),
	}));
}

async function searchWorkflowsRun(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	input: SearchWorkflowsInput,
): Promise<Result<WorkflowView[]>> {
	let rows = await listWorkflows(ctx.db, {
		ids: input.ids,
		...(input.teamIds?.length ? { teamIds: input.teamIds } : {}),
	});
	if (!ctx.internal) {
		const actor = await findUser(ctx.db, { id: ctx.actor });
		const callerTeamIds = actor?.teamIds ?? [];
		if (callerTeamIds.length > 0) rows = rows.filter((r) => callerTeamIds.includes(r.teamId));
	}
	let found = await views(ctx, deps, rows);
	const agentId = input.agentId;
	if (agentId)
		found = found.filter((w) =>
			w.steps.some((s) => s.who.type === "agent" && s.who.agentId === agentId),
		);
	return { ok: true, data: found };
}

/** Write a step's prompt into its document, making the document the first time. */
async function savePrompt(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	stepId: string,
	teamId: string,
	title: string,
	body: string,
	existing: { id: string; body: string } | undefined,
): Promise<Result<void>> {
	// @lore: internal: true is required — edit_document blocks workflow parentKind from external callers
	const internalCtx: ActionContext = { ...ctx, internal: true };
	if (existing && existing.body === body) return { ok: true, data: undefined };
	const result = existing
		? await deps.editDocument(internalCtx, { id: existing.id, body })
		: await deps.editDocument(internalCtx, {
				title,
				body,
				format: "markdown",
				status: "active",
				slot: "prompt",
				parent: { kind: "workflow", id: stepId },
				scopeKind: "team",
				scopeId: teamId,
			});
	return result.ok ? { ok: true, data: undefined } : { ok: false, problems: [...result.problems] };
}

/** Write a workflow's steps: validate the whole list, then put the rows and prompts in place. */
async function writeSteps(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	workflow: { id: string; teamId: string; name: string },
	inputs: readonly StepInput[],
	before: readonly WorkflowStepRow[],
): Promise<Result<void>> {
	const ids = inputs.map((s) => s.id ?? crypto.randomUUID());
	if (new Set(ids).size !== ids.length)
		return problem("duplicate_step", "Two steps have the same id.", "steps");
	const known = new Map(before.map((s) => [s.id, s]));
	const prompts = await promptsOf(ctx, deps, ids);
	for (const id of ids) {
		if (known.has(id)) continue;
		const elsewhere = await getStep(ctx.db, id);
		if (elsewhere || prompts.has(id))
			return problem("duplicate_step", `Step id '${id}' is already in use.`, "steps");
	}
	const stepIds = new Set(ids);
	for (const [i, step] of inputs.entries()) {
		const bad = await stepProblem(ctx, step, stepIds, i);
		if (bad) return bad;
	}
	const now = ctx.now;
	const rows: NewWorkflowStep[] = inputs.map((step, i) => {
		const id = ids[i] ?? "";
		const was = known.get(id);
		return {
			id,
			workflowId: workflow.id,
			position: i,
			who: JSON.stringify(step.who),
			event: step.event ?? null,
			filter: step.filter ? JSON.stringify(step.filter) : null,
			schedule: step.schedule ?? null,
			nextRunAt: step.schedule
				? was?.schedule === step.schedule && was.nextRunAt
					? was.nextRunAt
					: nextRunAtFor(step.schedule, now)
				: null,
			createdAt: was?.createdAt ?? now,
			updatedAt: now,
		};
	});
	await ctx.db.transaction((tx) => replaceSteps(tx, workflow.id, rows));
	for (const [i, step] of inputs.entries()) {
		const id = ids[i] ?? "";
		if (step.prompt === undefined) continue;
		const saved = await savePrompt(
			ctx,
			deps,
			id,
			workflow.teamId,
			inputs.length > 1 ? `${workflow.name} · step ${i + 1}` : workflow.name,
			step.prompt,
			prompts.get(id),
		);
		if (!saved.ok) return saved;
	}
	return { ok: true, data: undefined };
}

async function editWorkflowRun(
	ctx: ActionContext,
	deps: WorkflowActionsDeps,
	input: EditWorkflowInput,
): Promise<Result<WorkflowView[]>> {
	const now = ctx.now;
	const touched: string[] = [];

	for (const add of input.add ?? []) {
		if (!(await actorInTeam(ctx, add.teamId)))
			return problem("forbidden", "You are not in this team.", "teamId");
		const id = crypto.randomUUID();
		await insertWorkflow(ctx.db, {
			id,
			teamId: add.teamId,
			name: add.name,
			paused: add.paused ?? false,
			createdAt: now,
			updatedAt: now,
		});
		const written = await writeSteps(
			ctx,
			deps,
			{ id, teamId: add.teamId, name: add.name },
			add.steps,
			[],
		);
		if (!written.ok) {
			await deleteWorkflow(ctx.db, id);
			return written;
		}
		touched.push(id);
	}

	for (const change of input.change ?? []) {
		const existing = await getWorkflow(ctx.db, change.id);
		if (!existing) return problem("not_found", `No workflow '${change.id}'.`, "change");
		if (!(await actorInTeam(ctx, existing.teamId)))
			return problem("forbidden", "You are not in this team.", "change");
		const name = change.name ?? existing.name;
		if (change.steps !== undefined) {
			const before = await listSteps(ctx.db, [existing.id]);
			const written = await writeSteps(
				ctx,
				deps,
				{ id: existing.id, teamId: existing.teamId, name },
				change.steps,
				before,
			);
			if (!written.ok) return written;
		}
		await updateWorkflow(ctx.db, change.id, {
			updatedAt: now,
			...(change.name !== undefined ? { name: change.name } : {}),
			...(change.paused !== undefined ? { paused: change.paused } : {}),
		});
		await deps.onPluginPartEdited(ctx.db, "workflow", change.id, ctx.actor, now);
		touched.push(change.id);
	}

	for (const removeId of input.remove ?? []) {
		const existing = await getWorkflow(ctx.db, removeId);
		if (!existing) return problem("not_found", `No workflow '${removeId}'.`, "remove");
		if (!(await actorInTeam(ctx, existing.teamId)))
			return problem("forbidden", "You are not in this team.", "remove");
		await deleteWorkflow(ctx.db, removeId);
	}

	for (const stepId of input.run ?? []) {
		const step = await getStep(ctx.db, stepId);
		const workflow = step ? await getWorkflow(ctx.db, step.workflowId) : undefined;
		if (!(step && workflow)) return problem("not_found", `No step '${stepId}'.`, "run");
		if (!(await actorInTeam(ctx, workflow.teamId)))
			return problem("forbidden", "You are not in this team.", "run");
		const ran = await deps.runStep(ctx, workflow, step);
		if (!ran.ok) return ran;
		touched.push(workflow.id);
	}

	const rows = await listWorkflows(ctx.db, { ids: [...new Set(touched)] });
	return { ok: true, data: await views(ctx, deps, rows) };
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

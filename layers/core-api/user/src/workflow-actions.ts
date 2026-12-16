/**
 * `search_workflows` / `edit_workflow` — the user module's workflow action list.
 * Declared in `framework/domain-model/src/actions/workflow.ts`.
 */
import type { NewWorkflow } from "@hyperidle/db";
import {
	type EditWorkflowInput,
	editWorkflow as editWorkflowDeclaration,
	type Problem,
	type SearchWorkflowsInput,
	searchWorkflows as searchWorkflowsDeclaration,
	type WorkflowView,
} from "@hyperidle/domain-model";
import type { Action, ActionContext } from "./action-types.js";
import { nextCronMatch, parseCron } from "./cron.js";
import {
	deleteWorkflow,
	getWorkflow,
	insertWorkflow,
	listWorkflows,
	updateWorkflow,
} from "./workflows-store.js";

export interface WorkflowActionsDeps {
	/** `search_workflows` and `edit_workflow` need no external state beyond the workflows table. */
	readonly unused?: never;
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

function toView(row: Omit<NewWorkflow, "steps"> & { steps: string; id: string }): WorkflowView {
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
		documentId: null, // Phase A: prompt documents not yet wired to workflow views
	};
}

async function searchWorkflowsRun(
	ctx: ActionContext,
	input: SearchWorkflowsInput,
): Promise<Result<WorkflowView[]>> {
	const rows = await listWorkflows(ctx.db, {
		ids: input.ids,
		teamId: input.teamIds?.[0], // simplest: single-team filter
	});
	return { ok: true, data: rows.map(toView) };
}

async function editWorkflowRun(
	ctx: ActionContext,
	_deps: WorkflowActionsDeps,
	input: EditWorkflowInput,
): Promise<Result<WorkflowView[]>> {
	const now = ctx.now;
	const results: WorkflowView[] = [];

	for (const add of input.add ?? []) {
		const id = crypto.randomUUID();
		if (add.event === undefined && add.schedule === undefined) {
			return problem("trigger_required", "A workflow needs either an event or a schedule.", "add");
		}
		if (add.event !== undefined && add.schedule !== undefined) {
			return problem(
				"trigger_exclusive",
				"A workflow fires on exactly one of event or schedule.",
				"add",
			);
		}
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
		results.push(toView({ ...row, steps: row.steps as string }));
	}

	for (const change of input.change ?? []) {
		const existing = await getWorkflow(ctx.db, change.id);
		if (!existing) {
			return problem("not_found", `No workflow '${change.id}'.`, "change");
		}
		const patch: Parameters<typeof updateWorkflow>[2] = { updatedAt: now };
		if (change.name !== undefined) patch.name = change.name;
		if (change.paused !== undefined) patch.paused = change.paused;
		if (change.steps !== undefined) patch.steps = JSON.stringify(change.steps);
		if (change.filter !== undefined)
			patch.filter = change.filter ? JSON.stringify(change.filter) : null;
		if (change.event !== undefined) {
			patch.event = change.event;
			patch.schedule = null;
			patch.nextRunAt = null;
		}
		if (change.schedule !== undefined) {
			patch.event = null;
			patch.schedule = change.schedule;
			patch.nextRunAt = nextRunAtFor(change.schedule, now);
		}
		await updateWorkflow(ctx.db, change.id, patch);
		const updated = await getWorkflow(ctx.db, change.id);
		if (updated) results.push(toView(updated));
	}

	for (const removeId of input.remove ?? []) {
		await deleteWorkflow(ctx.db, removeId);
	}

	return { ok: true, data: results };
}

export function createWorkflowActions(_deps: WorkflowActionsDeps): readonly Action[] {
	const run = (ctx: ActionContext, input: EditWorkflowInput) => editWorkflowRun(ctx, _deps, input);
	return [
		{ declaration: searchWorkflowsDeclaration, run: searchWorkflowsRun } as Action,
		{ declaration: editWorkflowDeclaration, run } as Action,
	];
}

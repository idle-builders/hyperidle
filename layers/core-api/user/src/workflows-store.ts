/**
 * Workflows — the single owner of `workflows` and `workflow_steps` reads and writes.
 * A workflow is a team's named chain of steps; each step row is a routine with its own trigger.
 */
import {
	type HyperIdleDb,
	type NewWorkflow,
	type NewWorkflowStep,
	type Workflow,
	type WorkflowStepRow,
	workflowSteps,
	workflows,
} from "@hyperidle/db";
import { and, asc, eq, inArray, isNotNull, lte } from "drizzle-orm";

export type { NewWorkflow, NewWorkflowStep, Workflow, WorkflowStepRow };

export interface WorkflowsFilter {
	readonly ids?: readonly string[];
	/** Filter by any of these team ids — union across teams. */
	readonly teamIds?: readonly string[];
	readonly paused?: boolean;
}

export function listWorkflows(db: HyperIdleDb, filter: WorkflowsFilter = {}): Promise<Workflow[]> {
	if (filter.ids !== undefined && filter.ids.length === 0) return Promise.resolve([]);
	const preds = [];
	if (filter.ids !== undefined) preds.push(inArray(workflows.id, Array.from(filter.ids)));
	if (filter.teamIds !== undefined && filter.teamIds.length > 0) {
		preds.push(inArray(workflows.teamId, Array.from(filter.teamIds)));
	}
	if (filter.paused !== undefined) preds.push(eq(workflows.paused, filter.paused));
	return db
		.select()
		.from(workflows)
		.where(preds.length > 0 ? and(...preds) : undefined);
}

export async function getWorkflow(db: HyperIdleDb, id: string): Promise<Workflow | undefined> {
	const [row] = await db.select().from(workflows).where(eq(workflows.id, id)).limit(1);
	return row;
}

/** These workflows' steps, in order. */
export function listSteps(
	db: HyperIdleDb,
	workflowIds: readonly string[],
): Promise<WorkflowStepRow[]> {
	if (workflowIds.length === 0) return Promise.resolve([]);
	return db
		.select()
		.from(workflowSteps)
		.where(inArray(workflowSteps.workflowId, Array.from(workflowIds)))
		.orderBy(asc(workflowSteps.workflowId), asc(workflowSteps.position));
}

export async function getStep(db: HyperIdleDb, id: string): Promise<WorkflowStepRow | undefined> {
	const [row] = await db.select().from(workflowSteps).where(eq(workflowSteps.id, id)).limit(1);
	return row;
}

/** Steps of live workflows that listen for this event. */
export function listLiveStepsOn(
	db: HyperIdleDb,
	event: string,
): Promise<Array<{ step: WorkflowStepRow; workflow: Workflow }>> {
	return db
		.select({ step: workflowSteps, workflow: workflows })
		.from(workflowSteps)
		.innerJoin(workflows, eq(workflows.id, workflowSteps.workflowId))
		.where(and(eq(workflowSteps.event, event), eq(workflows.paused, false)));
}

/** Steps of live workflows whose schedule is due at `now`. */
export function listDueSteps(
	db: HyperIdleDb,
	now: string,
): Promise<Array<{ step: WorkflowStepRow; workflow: Workflow }>> {
	return db
		.select({ step: workflowSteps, workflow: workflows })
		.from(workflowSteps)
		.innerJoin(workflows, eq(workflows.id, workflowSteps.workflowId))
		.where(
			and(
				eq(workflows.paused, false),
				isNotNull(workflowSteps.nextRunAt),
				lte(workflowSteps.nextRunAt, now),
			),
		);
}

/**
 * Move a due schedule to its next run, only if it still stands at `dueAt`.
 * True for the one caller that moved it — that caller fires, any other does not.
 */
export async function claimStepRun(
	db: HyperIdleDb,
	id: string,
	dueAt: string,
	patch: { readonly nextRunAt: string | null; readonly updatedAt: string },
): Promise<boolean> {
	const moved = await db
		.update(workflowSteps)
		.set(patch)
		.where(and(eq(workflowSteps.id, id), eq(workflowSteps.nextRunAt, dueAt)))
		.returning({ id: workflowSteps.id });
	return moved.length > 0;
}

export async function insertWorkflow(
	db: HyperIdleDb,
	values: NewWorkflow,
	opts?: { readonly onConflictDoNothing?: boolean },
): Promise<Workflow | undefined> {
	const [row] = opts?.onConflictDoNothing
		? await db.insert(workflows).values(values).onConflictDoNothing().returning()
		: await db.insert(workflows).values(values).returning();
	if (!(row || opts?.onConflictDoNothing)) {
		throw new Error("insertWorkflow: insert returned no row");
	}
	return row;
}

export type WorkflowPatch = Partial<Pick<NewWorkflow, "name" | "paused" | "updatedAt">>;

export async function updateWorkflow(
	db: HyperIdleDb,
	id: string,
	patch: WorkflowPatch,
): Promise<void> {
	await db.update(workflows).set(patch).where(eq(workflows.id, id));
}

/** Put a workflow's steps to exactly these rows: kept ids are updated, others added, the rest removed. */
export async function replaceSteps(
	db: HyperIdleDb,
	workflowId: string,
	rows: readonly NewWorkflowStep[],
): Promise<void> {
	const before = await listSteps(db, [workflowId]);
	const keep = new Set(rows.map((r) => r.id));
	const gone = before.filter((s) => !keep.has(s.id)).map((s) => s.id);
	if (gone.length > 0) await db.delete(workflowSteps).where(inArray(workflowSteps.id, gone));
	const known = new Set(before.map((s) => s.id));
	for (const row of rows) {
		if (known.has(row.id)) {
			const { id, createdAt: _created, ...patch } = row;
			await db.update(workflowSteps).set(patch).where(eq(workflowSteps.id, id));
		} else {
			await db.insert(workflowSteps).values(row);
		}
	}
}

/** Pause or unpause every one of these workflows — plugin enable/disable lifecycle's `setLive`, batched by id. */
export async function setWorkflowsPaused(
	db: HyperIdleDb,
	ids: readonly string[],
	paused: boolean,
	updatedAt: string,
): Promise<void> {
	if (ids.length === 0) return;
	await db
		.update(workflows)
		.set({ paused, updatedAt })
		.where(inArray(workflows.id, Array.from(ids)));
}

/** Hard-delete every one of these workflows and their steps — a reinstall's cleanup. */
export async function deleteWorkflows(db: HyperIdleDb, ids: readonly string[]): Promise<void> {
	if (ids.length === 0) return;
	await db.delete(workflows).where(inArray(workflows.id, Array.from(ids)));
}

export async function deleteWorkflow(db: HyperIdleDb, id: string): Promise<void> {
	await db.delete(workflows).where(eq(workflows.id, id));
}

export async function insertStep(
	db: HyperIdleDb,
	values: NewWorkflowStep,
	opts?: { readonly onConflictDoNothing?: boolean },
): Promise<void> {
	if (opts?.onConflictDoNothing)
		await db.insert(workflowSteps).values(values).onConflictDoNothing();
	else await db.insert(workflowSteps).values(values);
}

export type StepPatch = Partial<
	Pick<NewWorkflowStep, "who" | "event" | "filter" | "schedule" | "nextRunAt" | "updatedAt">
>;

export async function updateStep(db: HyperIdleDb, id: string, patch: StepPatch): Promise<void> {
	await db.update(workflowSteps).set(patch).where(eq(workflowSteps.id, id));
}

/**
 * Workflows — the single owner of `workflows` row reads and writes.
 * A workflow is one row per `team · (event|schedule) · filter? · steps · paused`.
 */
import { type HyperIdleDb, type NewWorkflow, workflows } from "@hyperidle/db";
import { and, eq, inArray, isNotNull, lte } from "drizzle-orm";

export type NewWorkflowRow = NewWorkflow;

export interface WorkflowsFilter {
	readonly ids?: readonly string[];
	readonly teamId?: string;
	/** Filter by any of these team ids — union across teams. */
	readonly teamIds?: readonly string[];
	/** Filter to workflows whose only step names this agent. Applied in-memory (steps is JSON). */
	readonly agentId?: string;
	readonly paused?: boolean;
}

export async function listWorkflows(
	db: HyperIdleDb,
	filter: WorkflowsFilter = {},
): Promise<Array<typeof workflows.$inferSelect>> {
	if (filter.ids !== undefined && filter.ids.length === 0) return Promise.resolve([]);
	const preds = [];
	if (filter.ids !== undefined) preds.push(inArray(workflows.id, Array.from(filter.ids)));
	if (filter.teamId !== undefined) preds.push(eq(workflows.teamId, filter.teamId));
	if (filter.teamIds !== undefined && filter.teamIds.length > 0) {
		preds.push(inArray(workflows.teamId, Array.from(filter.teamIds)));
	}
	if (filter.paused !== undefined) preds.push(eq(workflows.paused, filter.paused));
	const rows = await db
		.select()
		.from(workflows)
		.where(preds.length > 0 ? and(...preds) : undefined);
	if (!filter.agentId) return rows;
	// @lore: agentId is inside JSON steps — filter in-memory rather than a JSON SQL expression
	const agentId = filter.agentId;
	return rows.filter((row) => {
		try {
			const steps = JSON.parse(row.steps) as Array<{
				who: { type: string; agentId?: string };
			}>;
			return (
				steps.length === 1 && steps[0]?.who.type === "agent" && steps[0].who.agentId === agentId
			);
		} catch {
			return false;
		}
	});
}

export async function getWorkflow(
	db: HyperIdleDb,
	id: string,
): Promise<typeof workflows.$inferSelect | undefined> {
	const [row] = await db.select().from(workflows).where(eq(workflows.id, id)).limit(1);
	return row;
}

export async function insertWorkflow(
	db: HyperIdleDb,
	values: NewWorkflowRow,
	opts?: { readonly onConflictDoNothing?: boolean },
): Promise<typeof workflows.$inferSelect | undefined> {
	const [row] = opts?.onConflictDoNothing
		? await db.insert(workflows).values(values).onConflictDoNothing().returning()
		: await db.insert(workflows).values(values).returning();
	if (!(row || opts?.onConflictDoNothing)) {
		throw new Error("insertWorkflow: insert returned no row");
	}
	return row;
}

export type WorkflowPatch = Partial<
	Pick<
		NewWorkflow,
		"name" | "event" | "filter" | "schedule" | "paused" | "nextRunAt" | "updatedAt" | "steps"
	>
>;

export async function updateWorkflow(
	db: HyperIdleDb,
	id: string,
	patch: WorkflowPatch,
): Promise<void> {
	await db.update(workflows).set(patch).where(eq(workflows.id, id));
}

/**
 * Move a due schedule to its next run, only if it is live and still stands at `dueAt`.
 * True for the one caller that moved it — that caller fires, any other does not.
 */
export async function claimWorkflowRun(
	db: HyperIdleDb,
	id: string,
	dueAt: string,
	patch: Pick<WorkflowPatch, "nextRunAt" | "updatedAt">,
): Promise<boolean> {
	const moved = await db
		.update(workflows)
		.set(patch)
		.where(and(eq(workflows.id, id), eq(workflows.nextRunAt, dueAt), eq(workflows.paused, false)))
		.returning({ id: workflows.id });
	return moved.length > 0;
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

/** Hard-delete every one of these workflows — a reinstall's cleanup. */
export async function deleteWorkflows(db: HyperIdleDb, ids: readonly string[]): Promise<void> {
	if (ids.length === 0) return;
	await db.delete(workflows).where(inArray(workflows.id, Array.from(ids)));
}

export async function deleteWorkflow(db: HyperIdleDb, id: string): Promise<void> {
	await db.delete(workflows).where(eq(workflows.id, id));
}

/** All workflows whose `nextRunAt` is at or before `now` and are not paused. */
export function listDueWorkflows(
	db: HyperIdleDb,
	now: string,
): Promise<Array<typeof workflows.$inferSelect>> {
	return db
		.select()
		.from(workflows)
		.where(
			and(
				eq(workflows.paused, false),
				isNotNull(workflows.nextRunAt),
				lte(workflows.nextRunAt, now),
			),
		);
}

/**
 * Follows and inbox — the single owner of `follows`/`inbox` row reads and writes.
 * A follow is one row per `user · event · objectId? · paused`; an inbox row is
 * one reason for a person to be notified.
 */
import {
	follows,
	type HyperIdleDb,
	inbox,
	type NewFollow,
	type NewInboxRow,
	type WriteExecutor,
} from "@hyperidle/db";
import { and, asc, desc, eq, inArray, isNotNull, isNull, lt, sql } from "drizzle-orm";

export type NewFollowRow = NewFollow;

export interface FollowsFilter {
	readonly ids?: readonly string[];
	readonly userId?: string;
	readonly event?: string;
	/** Only the follows that watch this one object. */
	readonly objectId?: string;
	readonly paused?: boolean;
}

export function listFollows(
	db: HyperIdleDb,
	filter: FollowsFilter = {},
): Promise<Array<typeof follows.$inferSelect>> {
	if (filter.ids !== undefined && filter.ids.length === 0) return Promise.resolve([]);
	const preds = [];
	if (filter.ids !== undefined) preds.push(inArray(follows.id, Array.from(filter.ids)));
	if (filter.userId !== undefined) preds.push(eq(follows.userId, filter.userId));
	if (filter.event !== undefined) preds.push(eq(follows.event, filter.event));
	if (filter.objectId !== undefined) preds.push(eq(follows.objectId, filter.objectId));
	if (filter.paused !== undefined) preds.push(eq(follows.paused, filter.paused));
	return db
		.select()
		.from(follows)
		.where(preds.length > 0 ? and(...preds) : undefined);
}

export async function getFollow(
	db: HyperIdleDb,
	id: string,
): Promise<typeof follows.$inferSelect | undefined> {
	const [row] = await db.select().from(follows).where(eq(follows.id, id)).limit(1);
	return row;
}

export async function insertFollow(
	db: HyperIdleDb,
	values: NewFollowRow,
	opts?: { readonly onConflictDoNothing?: boolean },
): Promise<typeof follows.$inferSelect | undefined> {
	const [row] = opts?.onConflictDoNothing
		? await db.insert(follows).values(values).onConflictDoNothing().returning()
		: await db.insert(follows).values(values).returning();
	if (!(row || opts?.onConflictDoNothing)) {
		throw new Error("insertFollow: insert returned no row");
	}
	return row;
}

export type FollowPatch = Partial<Pick<NewFollow, "paused" | "updatedAt">>;

export async function updateFollow(db: HyperIdleDb, id: string, patch: FollowPatch): Promise<void> {
	await db.update(follows).set(patch).where(eq(follows.id, id));
}

/** Pause or unpause every one of these follows — plugin enable/disable lifecycle's `setLive`, batched by id. */
export async function setFollowsPaused(
	db: HyperIdleDb,
	ids: readonly string[],
	paused: boolean,
	updatedAt: string,
): Promise<void> {
	if (ids.length === 0) return;
	await db
		.update(follows)
		.set({ paused, updatedAt })
		.where(inArray(follows.id, Array.from(ids)));
}

/** Hard-delete every one of these follows — a reinstall's cleanup. */
export async function deleteFollows(db: HyperIdleDb, ids: readonly string[]): Promise<void> {
	if (ids.length === 0) return;
	await db.delete(follows).where(inArray(follows.id, Array.from(ids)));
}

export async function deleteFollow(db: HyperIdleDb, id: string): Promise<void> {
	await db.delete(follows).where(eq(follows.id, id));
}

// ---------------------------------------------------------------------------
// Inbox
// ---------------------------------------------------------------------------

export interface InboxRowFilter {
	readonly offset?: number;
	readonly userId: string;
	readonly limit?: number;
	/** Only the rows not yet read — task_stop rows first, then oldest — what an agent's runner works through. */
	readonly unread?: boolean;
}

/** Newest first — `open_user`'s "newest 50" — or, `unread`, task_stop rows first then oldest. */
export function listInboxRows(
	db: HyperIdleDb,
	filter: InboxRowFilter,
): Promise<Array<typeof inbox.$inferSelect>> {
	const q = filter.unread
		? db
				.select()
				.from(inbox)
				.where(and(eq(inbox.userId, filter.userId), isNull(inbox.readAt)))
				// @lore: task_stop rows — always sort first; inbox page 1 always contains them even when other rows are held back.
				.orderBy(
					sql<number>`case when ${inbox.reason} = 'task_stop' then 0 else 1 end`,
					asc(inbox.createdAt),
					asc(inbox.id),
				)
		: db
				.select()
				.from(inbox)
				.where(eq(inbox.userId, filter.userId))
				.orderBy(desc(inbox.createdAt), desc(inbox.id));
	return filter.limit !== undefined ? q.limit(filter.limit).offset(filter.offset ?? 0) : q;
}

/** Idempotent on `(userId, key)` — the same wake is one row. */
export async function insertInboxRow(
	db: WriteExecutor,
	values: NewInboxRow,
): Promise<typeof inbox.$inferSelect | undefined> {
	const [row] = await db.insert(inbox).values(values).onConflictDoNothing().returning();
	return row;
}

/** `seen: "all"` marks every unseen row for this user; a list marks only those rows. */
export async function markInboxSeen(
	db: HyperIdleDb,
	userId: string,
	ids: "all" | readonly string[],
	seenAt: string,
): Promise<void> {
	const scope =
		ids === "all"
			? and(eq(inbox.userId, userId), isNull(inbox.seenAt))
			: and(eq(inbox.userId, userId), inArray(inbox.id, Array.from(ids)));
	await db.update(inbox).set({ seenAt }).where(scope);
}

export async function markInboxRead(
	db: HyperIdleDb,
	userId: string,
	ids: readonly string[],
	readAt: string,
): Promise<void> {
	if (ids.length === 0) return;
	await db
		.update(inbox)
		.set({ readAt, seenAt: readAt })
		.where(and(eq(inbox.userId, userId), inArray(inbox.id, Array.from(ids))));
}

/** Delete every read inbox row written before `cutoff`. Returns the count deleted. */
export async function deleteReadInboxRowsBefore(db: HyperIdleDb, cutoff: string): Promise<number> {
	const deleted = await db
		.delete(inbox)
		.where(and(isNotNull(inbox.readAt), lt(inbox.createdAt, cutoff)))
		.returning({ id: inbox.id });
	return deleted.length;
}

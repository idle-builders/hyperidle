import {
	type HyperIdleDb,
	type Message,
	messages,
	type NewMessage,
	type NewThread,
	type Thread,
	threads,
	type WriteExecutor,
} from "@hyperidle/db";
import { huddlePayloadSchema } from "@hyperidle/domain-model";
import { and, asc, desc, eq, gte, inArray, isNull, like, or, type SQL, sql } from "drizzle-orm";
import { isRelayAllowed } from "./huddle-operations.js";

// =============================================================================
// Filter types
// =============================================================================

export interface ThreadFilter {
	readonly id?: string;
	readonly directKey?: string;
	readonly host?: { readonly kind: string; readonly id: string };
	readonly hostKind?: string;
	readonly pinned?: boolean;
	readonly participantProbe?: string;
	readonly ids?: string[];
	/** `false` → add `deletedAt IS NULL`. Absent/`true` → include deleted rows. */
	readonly includeDeleted?: boolean;
	readonly order?: "lastActive";
	readonly limit?: number;
}

export interface MessageFilter {
	readonly id?: string;
	readonly clientKey?: string;
	readonly senderId?: string;
	readonly threadId?: string;
	readonly threadIds?: string[];
	readonly types?: string[];
	readonly unresolved?: boolean;
	readonly includeDeleted?: boolean;
	readonly threadInitiatorId?: string;
	readonly since?: string;
	readonly order?: "createdAt";
	readonly dir?: "asc" | "desc";
	readonly tiebreakId?: boolean;
	readonly limit?: number;
}

// =============================================================================
// CRUD writes
// =============================================================================

export async function insertThread(exec: HyperIdleDb, values: NewThread): Promise<void> {
	await exec.insert(threads).values(values);
}

// @lore: direct-thread INSERT ON CONFLICT (direct_key) DO NOTHING; READ COMMITTED waits on concurrent insert; undefined means re-read with findThreadForUpdate
export async function insertDirectThread(
	exec: HyperIdleDb,
	values: NewThread & { directKey: string },
): Promise<Thread | undefined> {
	const [row] = await exec
		.insert(threads)
		.values(values)
		.onConflictDoNothing({
			target: threads.directKey,
			where: sql`${threads.directKey} IS NOT NULL`,
		})
		.returning();
	return row;
}

export async function updateThread(
	exec: WriteExecutor,
	id: string,
	patch: Partial<NewThread>,
): Promise<void> {
	await exec.update(threads).set(patch).where(eq(threads.id, id));
}

export async function insertMessage(exec: HyperIdleDb, values: NewMessage): Promise<void> {
	await exec.insert(messages).values(values);
}

export async function updateMessage(
	exec: HyperIdleDb,
	id: string,
	patch: Partial<NewMessage>,
): Promise<void> {
	await exec.update(messages).set(patch).where(eq(messages.id, id));
}

/**
 * Verdict-race resolve: set `resolvedAt` only if the message is still
 * unresolved. First-verdict-wins — the caller checks `.length`.
 */
export function resolveMessageIfUnresolved(
	exec: HyperIdleDb,
	id: string,
	resolvedAt: string,
): Promise<{ id: string }[]> {
	return exec
		.update(messages)
		.set({ resolvedAt })
		.where(and(eq(messages.id, id), isNull(messages.resolvedAt)))
		.returning({ id: messages.id });
}

// =============================================================================
// Thread reads
// =============================================================================

function buildThreadConds(f: ThreadFilter): SQL[] {
	const conds: SQL[] = [];
	if (f.id !== undefined) conds.push(eq(threads.id, f.id));
	if (f.directKey !== undefined) conds.push(eq(threads.directKey, f.directKey));
	if (f.host !== undefined) {
		conds.push(eq(threads.hostKind, f.host.kind));
		conds.push(eq(threads.hostId, f.host.id));
	}
	if (f.hostKind !== undefined) conds.push(eq(threads.hostKind, f.hostKind));
	if (f.pinned !== undefined) conds.push(eq(threads.pinned, f.pinned));
	if (f.participantProbe !== undefined)
		conds.push(sql`${threads.participants} LIKE ${f.participantProbe} ESCAPE '\\'`);
	if (f.ids !== undefined && f.ids.length > 0) conds.push(inArray(threads.id, f.ids));
	if (f.includeDeleted === false) conds.push(isNull(threads.deletedAt));
	return conds;
}

function buildWhere(conds: SQL[]): SQL | undefined {
	if (conds.length === 0) return undefined;
	if (conds.length === 1) return conds[0];
	return and(...conds);
}

export async function findThread(exec: HyperIdleDb, q: ThreadFilter): Promise<Thread | undefined> {
	const w = buildWhere(buildThreadConds(q));
	let base = exec.select().from(threads).$dynamic();
	if (w !== undefined) base = base.where(w);
	const [row] = await base.limit(1);
	return row;
}

// @lore: findThreadForUpdate — SELECT FOR UPDATE; read inside tx before membership change; lock serialises concurrent posts; takes id or directKey
export async function findThreadForUpdate(
	exec: WriteExecutor,
	q: Pick<ThreadFilter, "id" | "directKey">,
): Promise<Thread | undefined> {
	const w = buildWhere(buildThreadConds(q));
	let base = exec.select().from(threads).$dynamic();
	if (w !== undefined) base = base.where(w);
	const [row] = await base.for("update").limit(1);
	return row;
}

export function listThreads(exec: WriteExecutor, f: ThreadFilter): Promise<Thread[]> {
	const w = buildWhere(buildThreadConds(f));
	let q = exec.select().from(threads).$dynamic();
	if (w !== undefined) q = q.where(w);
	if (f.order === "lastActive") q = q.orderBy(desc(threads.lastActiveAt), desc(threads.id));
	if (f.limit !== undefined) q = q.limit(f.limit);
	return q;
}

// =============================================================================
// Message reads
// =============================================================================

export async function findMessage(
	exec: HyperIdleDb,
	q: MessageFilter,
): Promise<Message | undefined> {
	const conds: SQL[] = [];
	if (q.id !== undefined) conds.push(eq(messages.id, q.id));
	if (q.clientKey !== undefined) conds.push(eq(messages.clientKey, q.clientKey));
	if (q.senderId !== undefined) conds.push(eq(messages.senderId, q.senderId));
	if (q.threadId !== undefined) conds.push(eq(messages.threadId, q.threadId));

	const w = buildWhere(conds);
	let base = exec.select().from(messages).$dynamic();
	if (w !== undefined) base = base.where(w);
	const [row] = await base.limit(1);
	return row;
}

export function listMessages(exec: WriteExecutor, f: MessageFilter): Promise<Message[]> {
	const conds: SQL[] = [];
	if (f.id !== undefined) conds.push(eq(messages.id, f.id));
	if (f.clientKey !== undefined) conds.push(eq(messages.clientKey, f.clientKey));
	if (f.senderId !== undefined) conds.push(eq(messages.senderId, f.senderId));
	if (f.threadId !== undefined) conds.push(eq(messages.threadId, f.threadId));
	if (f.threadIds !== undefined && f.threadIds.length > 0)
		conds.push(inArray(messages.threadId, f.threadIds));
	if (f.types !== undefined && f.types.length > 0) conds.push(inArray(messages.type, f.types));
	if (f.unresolved === true) conds.push(sql`${messages.resolvedAt} IS NULL`);
	if (f.includeDeleted === false) conds.push(sql`${messages.deletedAt} IS NULL`);
	if (f.since !== undefined) conds.push(gte(messages.createdAt, f.since));
	if (f.threadInitiatorId !== undefined) {
		const sub = exec
			.select({ id: threads.id })
			.from(threads)
			.where(eq(threads.initiatorId, f.threadInitiatorId));
		conds.push(inArray(messages.threadId, sub));
	}

	const w = buildWhere(conds);
	let q = exec.select().from(messages).$dynamic();
	if (w !== undefined) q = q.where(w);
	if (f.order === "createdAt") {
		const dir = f.dir ?? "asc";
		const primary = dir === "desc" ? desc(messages.createdAt) : asc(messages.createdAt);
		if (f.tiebreakId) {
			const secondary = dir === "desc" ? desc(messages.id) : asc(messages.id);
			q = q.orderBy(primary, secondary);
		} else {
			q = q.orderBy(primary);
		}
	}
	if (f.limit !== undefined) q = q.limit(f.limit);
	return q;
}

/** The live huddle message in a thread, if any (type "huddle", payload.endedAt null). */
export async function findLiveHuddleForThread(
	exec: HyperIdleDb,
	threadId: string,
): Promise<Message | undefined> {
	const rows = await exec
		.select()
		.from(messages)
		.where(and(eq(messages.threadId, threadId), eq(messages.type, "huddle")));
	return rows.find((r) => {
		try {
			const p = JSON.parse(r.payload) as { endedAt?: unknown };
			return p.endedAt === null || p.endedAt === undefined;
		} catch {
			return false;
		}
	});
}

/** Whether a call signal from `from` may reach `to`: both are in the stored huddle, and it is live. */
export async function canRelayHuddleSignal(
	exec: HyperIdleDb,
	huddleId: string,
	from: string,
	to: string,
): Promise<boolean> {
	const [row] = await exec
		.select()
		.from(messages)
		.where(and(eq(messages.id, huddleId), eq(messages.type, "huddle")))
		.limit(1);
	if (!row) return false;
	const parsed = huddlePayloadSchema.safeParse(JSON.parse(row.payload));
	return parsed.success && isRelayAllowed(parsed.data, from, to);
}

/** Ends every live huddle and takes everyone out. For server start, when nobody can be connected yet. */
export async function endLiveHuddles(exec: HyperIdleDb, now: string): Promise<void> {
	const rows = await exec
		.select()
		.from(messages)
		.where(and(eq(messages.type, "huddle"), like(messages.payload, '%"endedAt":null%')));
	for (const row of rows) {
		const parsed = huddlePayloadSchema.safeParse(JSON.parse(row.payload));
		if (!parsed.success) continue;
		const people = parsed.data.people.map((p) => ({ ...p, leftAt: p.leftAt ?? now }));
		await exec
			.update(messages)
			.set({ payload: JSON.stringify({ ...parsed.data, people, endedAt: now }) })
			.where(eq(messages.id, row.id));
	}
}

/** All live huddles a person is currently in (for dropped-connection cleanup). */
export async function findLiveHuddlesForPerson(
	exec: HyperIdleDb,
	personId: string,
): Promise<Message[]> {
	const rows = await exec
		.select()
		.from(messages)
		.where(and(eq(messages.type, "huddle"), like(messages.payload, '%"endedAt":null%')));
	return rows.filter((r) => {
		try {
			const p = JSON.parse(r.payload) as {
				endedAt?: unknown;
				people?: Array<{ id: string; leftAt: string | null }>;
			};
			if (p.endedAt !== null && p.endedAt !== undefined) return false;
			return p.people?.some((person) => person.id === personId && person.leftAt === null) ?? false;
		} catch {
			return false;
		}
	});
}

/**
 * The latest non-deleted message per thread, for `search_threads`'s
 * `lastMessagePreview` — one query for every thread id in the result page,
 * never one `listMessages` call per thread. A thread
 * with no messages simply has no row in the result; the caller looks each
 * thread id up in a `Map` and treats a miss as "no preview".
 */
export function listLastMessagePerThread(
	exec: HyperIdleDb,
	threadIds: readonly string[],
): Promise<Message[]> {
	if (threadIds.length === 0) return Promise.resolve([]);
	return exec
		.selectDistinctOn([messages.threadId])
		.from(messages)
		.where(and(inArray(messages.threadId, threadIds), isNull(messages.deletedAt)))
		.orderBy(messages.threadId, desc(messages.createdAt), desc(messages.id));
}

// =============================================================================
// Joined / aggregate surfaces
// =============================================================================

// Older rows store JSON in text columns. Guard each cast, including malformed
// UTF escapes that PostgreSQL's JSONB parser rejects.
function searchJson(column: typeof messages.payload | typeof threads.participants): SQL {
	return sql`case when pg_input_is_valid(${column}, 'jsonb') then ${column}::jsonb end`;
}

const searchPayload = searchJson(messages.payload);
const messageText = sql<
	string | null
>`case when jsonb_typeof(${searchPayload}->'text') = 'string' then ${searchPayload}->>'text' end`;
const htmlMessage = sql<boolean>`coalesce(${searchPayload}->>'format' = 'html', false)`;
const liveMessage = and(
	isNull(messages.deletedAt),
	isNull(messages.redactedAt),
	sql`${searchPayload}->'redacted' is distinct from 'true'::jsonb`,
);

function searchParticipant(actor: string) {
	const participants = searchJson(threads.participants);
	return sql`jsonb_typeof(${participants}) = 'array'
 and not jsonb_path_exists(${participants}, '$[*] ? (@.type() != "string" || @ == "")')
 and ${participants} @> ${JSON.stringify([actor])}::jsonb`;
}

function searchMatch(value: SQL | typeof threads.title, pattern: string) {
	return sql<boolean>`${value} ilike ${pattern} escape '\\'`;
}

// Keep this SQL prefilter conservative. Unicode case folding can differ between
// PostgreSQL and JS (e.g. Greek final sigma). Verify decoded metadata in JS.
export function appSearchPattern(query: string): string {
	const words = query.match(/[a-zA-Z0-9]+/g) ?? [];
	const longest = words.reduce((best, word) => (word.length > best.length ? word : best), "");
	return `%${longest}%`;
}

function matchingApp(pattern: string) {
	return and(htmlMessage, searchMatch(messageText, pattern));
}

function matchingPlainText(pattern: string) {
	return and(sql`not ${htmlMessage}`, searchMatch(messageText, pattern));
}

interface ThreadSearchCursor {
	readonly lastActiveAt: string;
	readonly id: string;
	readonly messageId?: string | null;
}

/** Title hits use host access. Only members can search message content. */
export function searchConversations(
	exec: HyperIdleDb,
	actor: string,
	pattern: string,
	appPattern: string,
	limit: number,
	after?: ThreadSearchCursor,
) {
	const titleMatch = sql<boolean>`coalesce(${searchMatch(threads.title, pattern)}, false)`;
	return exec
		.select({
			id: threads.id,
			hostKind: threads.hostKind,
			hostId: threads.hostId,
			lastActiveAt: threads.lastActiveAt,
			participants: threads.participants,
			messageId: sql<string | null>`${messages.id}`,
			appText: sql<string | null>`case when ${htmlMessage} then ${messageText} end`,
		})
		.from(threads)
		.leftJoin(
			messages,
			and(
				eq(messages.threadId, threads.id),
				sql`not ${titleMatch}`,
				searchParticipant(actor),
				liveMessage,
				or(matchingPlainText(pattern), matchingApp(appPattern)),
			),
		)
		.where(
			and(
				isNull(threads.deletedAt),
				or(titleMatch, sql`${messages.id} is not null`),
				after &&
					or(
						sql`(${threads.lastActiveAt}, ${threads.id}) < (${after.lastActiveAt}, ${after.id})`,
						after.messageId != null
							? and(eq(threads.id, after.id), sql`${messages.id} > ${after.messageId}`)
							: undefined,
					),
			),
		)
		.orderBy(desc(threads.lastActiveAt), desc(threads.id), asc(messages.id))
		.limit(limit);
}

export function searchParticipantContent(
	exec: HyperIdleDb,
	actor: string,
	pattern: string,
	appPattern: string,
	kind: "conversation" | "app",
	offset: number,
	limit: number,
	after?: { at: string; id: string },
) {
	const conversation = kind === "conversation";
	const appCandidate = matchingApp(appPattern);
	return exec
		.select({
			id: threads.id,
			hostId: threads.hostId,
			hostKind: threads.hostKind,
			title: threads.title,
			lastActiveAt: threads.lastActiveAt,
			messageId: sql<string | null>`${messages.id}`,
			messageAt: sql<string | null>`${messages.createdAt}`,
			text: messageText,
			html: htmlMessage,
		})
		.from(threads)
		.leftJoin(
			messages,
			and(
				eq(messages.threadId, threads.id),
				liveMessage,
				conversation ? or(appCandidate, matchingPlainText(pattern)) : appCandidate,
			),
		)
		.where(
			and(
				isNull(threads.deletedAt),
				after &&
					sql`(${threads.lastActiveAt} < ${after.at} or (${threads.lastActiveAt} = ${after.at} and ${threads.id} > ${after.id}))`,
				searchParticipant(actor),
				conversation
					? or(sql`${messages.id} is not null`, searchMatch(threads.title, pattern))
					: sql`${messages.id} is not null`,
			),
		)
		.orderBy(
			...(conversation
				? [desc(threads.lastActiveAt), asc(threads.id), asc(messages.createdAt), asc(messages.id)]
				: [desc(messages.createdAt), asc(messages.id)]),
		)
		.limit(limit)
		.offset(offset);
}

export function firstConversationSearchTexts(exec: HyperIdleDb, threadIds: string[]) {
	return exec
		.selectDistinctOn([messages.threadId], {
			threadId: messages.threadId,
			text: messageText,
			html: htmlMessage,
		})
		.from(messages)
		.where(and(inArray(messages.threadId, threadIds), liveMessage, sql`${messageText} is not null`))
		.orderBy(asc(messages.threadId), asc(messages.createdAt), asc(messages.id));
}

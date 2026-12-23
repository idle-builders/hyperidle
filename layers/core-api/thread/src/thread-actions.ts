import { randomUUID } from "node:crypto";
import type {
	HyperIdleDb,
	Message as MessageRow,
	NewChange,
	NewMessage,
	NewThread,
	Team,
	User,
	WriteExecutor,
} from "@hyperidle/db";
import {
	type ActionResult,
	type AdjustThreadInput,
	adjustThread as adjustThreadDeclaration,
	adjustThreadInvariants,
	agentsToWake,
	appTitle,
	canPostToThread,
	canReadThread,
	canWriteThread,
	computeThreadNeed,
	type DocumentRow,
	documentAnchorProblems,
	type HostKind,
	type HuddlePayload,
	huddlePayloadSchema,
	type Identity,
	IdentitySchema,
	isRedactedPayload,
	type Message,
	MessageSchema,
	type MessageType,
	type OpenThreadInput,
	openThread as openThreadDeclaration,
	type Problem,
	pinProblems,
	proposedChangeSchema,
	resolvesMessageInvariants,
	reviewPayloadSchema,
	type SearchDocumentsInput,
	type SearchThreadsInput,
	type SendMessageInput,
	type SendMessageOutput,
	SYSTEM_ACTOR_ID,
	SYSTEM_ACTOR_NAME,
	searchThreads as searchThreadsDeclaration,
	sendMessage as sendMessageDeclaration,
	sendMessageInvariants,
	type Thread,
	type ThreadListRow,
	type ThreadView,
	threadParticipantsSchema,
	verdictEffectSchema,
} from "@hyperidle/domain-model";
import { type ChangesRow, objectEvent } from "@hyperidle/event-bus";
import type { Action, ActionContext } from "./action-types.js";
import { applyHuddleJoin, applyHuddleLeave } from "./huddle-operations.js";
import { resolveMentionsForMessage } from "./mention-resolver.js";
import * as store from "./thread-service.js";
import { resolveThreadTitles, type TitleLadderDeps } from "./title-ladder.js";

/**
 * The thread module's outward-facing deps — every one a sibling Service, the
 * seam, or the websocket hub.
 */
/** A user row with every team they are in — one for an agent. */
type UserWithTeams = User & { readonly teamIds: readonly string[] };

/** One row for an agent's inbox; the binding writes it only for an agent that can run. */
export interface AgentInboxTell {
	readonly userId: string;
	readonly reason: "message" | "review_answered";
	readonly key: string;
	readonly objectId: string;
	readonly changeId?: string;
}

export interface ThreadActionsDeps {
	readableDocumentIds(
		exec: WriteExecutor,
		actor: string,
		ids: readonly string[],
	): Promise<ReadonlySet<string>>;
	readonly changes: {
		appendChange(exec: WriteExecutor, row: NewChange): Promise<unknown>;
	};
	readonly users: {
		getUserById(exec: WriteExecutor, id: string): Promise<UserWithTeams | undefined>;
		listByIds(exec: WriteExecutor, ids: readonly string[]): Promise<readonly User[]>;
		/**
		 * The one human an agent answers to when it has no thread and named no
		 * recipient. Team's humans first, then any human; first by
		 * (createdAt, id).
		 */
		soleHumanForAgent(exec: WriteExecutor, agentId: string): Promise<User | undefined>;
		/** Everyone — `resolveMentionsForMessage`'s pool; a nested Service may not import `@hyperidle/user` directly. */
		listEveryone(exec: WriteExecutor): Promise<readonly User[]>;
		/** Create the user row for one session of an agent program. */
		createRun(
			exec: WriteExecutor,
			options: {
				id: string;
				teamId: string | undefined;
				actorId: string;
				program: string;
				discipline?: string | null;
				sourceDocumentId?: string;
				now: string;
			},
		): Promise<void>;
		/** Retire `id` when it is a run; a named agent is left as it is. */
		retireRun(exec: WriteExecutor, id: string): Promise<boolean>;
	};
	/** The ONE door onto `document` — thread never imports `@hyperidle/document`, never opens a document, and never calls this inside its own open transaction (a runner call inside `ctx.db.transaction` hangs PGlite). */
	readonly searchDocuments: (
		ctx: ActionContext,
		input: SearchDocumentsInput,
	) => Promise<ActionResult<DocumentRow[]>>;
	readonly org: { getTeam(exec: WriteExecutor, q: { id: string }): Promise<Team | undefined> };
	/** The title of the top task each thread was made with, by thread id — a task thread's name. */
	readonly taskTitles: (
		exec: WriteExecutor,
		threadIds: readonly string[],
	) => Promise<ReadonlyMap<string, string>>;
	/** False if the agent can't run or the task no longer waits on this review. */
	readonly stageMessage: (
		exec: WriteExecutor,
		tell: AgentInboxTell,
		now: string,
		reviewTaskId?: string,
	) => Promise<false | (() => void) | undefined>;
	readonly stageReview: (
		tx: WriteExecutor,
		ctx: ActionContext,
		taskId: string,
	) => Promise<{
		currentId: string | null;
		apply: (
			reviewId: string,
			action: "submit" | "withdraw" | "approve" | "reject",
			agentResumes: boolean,
		) => Promise<ActionResult<() => void>>;
	}>;
	readonly wsPush?: (topic: string, envelope: unknown) => void;
}

// ---------------------------------------------------------------------------
// Row <-> domain mapping
// ---------------------------------------------------------------------------

function parseParticipants(raw: string): string[] {
	try {
		return threadParticipantsSchema.parse(JSON.parse(raw));
	} catch {
		return [];
	}
}

function rowToThread(
	row: {
		id: string;
		hostKind: string;
		hostId: string;
		initiatorId: string;
		participants: string;
		title: string | null;
		pinned: boolean;
		position: number;
		resolvedAt: string | null;
		deletedAt: string | null;
		lastActiveAt: string;
		createdAt: string;
	},
	computedTitle: string,
): Thread {
	return {
		id: row.id,
		hostKind: row.hostKind as HostKind,
		hostId: row.hostId,
		initiatorId: row.initiatorId,
		members: parseParticipants(row.participants),
		title: row.title,
		computedTitle,
		pinned: row.pinned,
		position: row.position,
		resolvedAt: row.resolvedAt,
		deletedAt: row.deletedAt,
		lastActiveAt: row.lastActiveAt,
		createdAt: row.createdAt,
	};
}

/** Everyone whose latest message in the thread mentions `senderId` — those waiting on its reply. */
async function askedBy(db: WriteExecutor, threadId: string, senderId: string): Promise<string[]> {
	const rows = await store.listMessages(db, {
		threadId,
		order: "createdAt",
		dir: "desc",
		tiebreakId: true,
	});
	const seen = new Set<string>([senderId]);
	const askers: string[] = [];
	for (const row of rows) {
		if (seen.has(row.senderId) || row.deletedAt !== null) continue;
		seen.add(row.senderId);
		const refs = (
			JSON.parse(row.payload) as { refs?: Array<{ kind?: string; identityId?: string }> }
		).refs;
		if (refs?.some((r) => r.kind === "mention" && r.identityId === senderId))
			askers.push(row.senderId);
	}
	return askers;
}

function parseJson(raw: string): unknown {
	try {
		return JSON.parse(raw);
	} catch {
		return null;
	}
}

function isUnavailableMessage(row: MessageRow): boolean {
	return (
		row.deletedAt !== null || row.redactedAt !== null || isRedactedPayload(parseJson(row.payload))
	);
}

const MESSAGE_CHANGED_PROBLEM: Problem = {
	code: "message_changed",
	message: "The message changed before this write.",
};

function messageFields(row: Omit<MessageRow, "payload">) {
	return {
		id: row.id,
		threadId: row.threadId,
		senderId: row.senderId,
		type: row.type,
		clientKey: row.clientKey,
		resolvedAt: row.resolvedAt,
		deletedAt: row.deletedAt,
		redactedAt: row.redactedAt,
		createdAt: row.createdAt,
	};
}

function rowToMessage(row: MessageRow): Message {
	return MessageSchema.parse({
		...messageFields(row),
		payload: JSON.parse(row.payload) as unknown,
	});
}

function toIdentity(user: User): Identity {
	return IdentitySchema.parse({
		id: user.id,
		name: user.name,
		discipline: user.discipline,
		isAgent: user.kind === "ai",
	});
}

/**
 * The ladder's batched title lookup, bound to ONE `search_documents({ids})`
 * call however many document-hosted rows are in play — never a per-id loop.
 * A missing/invisible document has no entry in the returned map and the
 * ladder's own fallback ("Deleted document") takes over.
 */
/** A review's named reviewer, when it has one. */
function reviewerOf(m: { readonly type: string; readonly payload: string }): {
	readonly reviewer?: string;
} {
	if (m.type !== "review") return {};
	const parsed = reviewPayloadSchema.safeParse(JSON.parse(m.payload));
	return parsed.success && parsed.data.reviewer ? { reviewer: parsed.data.reviewer } : {};
}

/** A message's one-line preview (an answer previews its option, a verdict its decision), and whether it mentions `viewer`. */
function readPreview(
	rawPayload: string,
	viewer: string,
): { readonly preview: string | null; readonly mentions: boolean } {
	try {
		const payload = JSON.parse(rawPayload) as {
			text?: string;
			format?: string;
			title?: string;
			option?: string;
			decision?: string;
			note?: string;
			refs?: ReadonlyArray<{ kind?: string; identityId?: string }>;
		};
		const verdict =
			payload.decision === "approve"
				? "Approved"
				: payload.decision === "reject"
					? `Rejected: ${payload.note ?? ""}`
					: undefined;
		if (payload.format === "html") {
			const title = appTitle(payload.text ?? "");
			return { preview: title ? `App: ${title}` : "An app", mentions: false };
		}
		return {
			preview: payload.text ?? payload.title ?? payload.option ?? verdict ?? null,
			mentions: (payload.refs ?? []).some((r) => r.kind === "mention" && r.identityId === viewer),
		};
	} catch {
		return { preview: null, mentions: false };
	}
}

function documentTitleLookup(
	ctx: ActionContext,
	deps: Pick<ThreadActionsDeps, "searchDocuments">,
): (db: HyperIdleDb, ids: readonly string[]) => Promise<ReadonlyMap<string, string>> {
	return async (_db, ids) => {
		if (ids.length === 0) return new Map();
		const result = await deps.searchDocuments(ctx, { ids: [...ids] });
		return result.ok ? new Map(result.data.map((doc) => [doc.id, doc.title])) : new Map();
	};
}

function titleLookups(ctx: ActionContext, deps: ThreadReadDeps): TitleLadderDeps {
	return {
		listUserNames: async (d, ids) => {
			const rows = await deps.users.listByIds(d, ids);
			return new Map(
				rows.map((r) => [
					r.id,
					{ name: r.name, ownerUserId: r.ownerUserId, retired: isEndedRun(r) },
				]),
			);
		},
		getDocumentTitles: documentTitleLookup(ctx, deps),
		getTaskTitles: (d, threadIds) => deps.taskTitles(d, threadIds),
	};
}

function isEndedRun(user: User): boolean {
	return Boolean(user.run) && user.status === "retired";
}

async function computeComputedTitle(
	ctx: ActionContext,
	row: Parameters<typeof rowToThread>[0],
	deps: ThreadReadDeps,
): Promise<string> {
	const titles = await resolveThreadTitles(
		ctx.db,
		[row as never],
		ctx.actor,
		titleLookups(ctx, deps),
	);
	return titles.get(row.id) ?? "Untitled conversation";
}

/** Only the fields that differ (plus `id`) — the `changes` row's diff shape. */
function diffFields(
	id: string,
	before: Record<string, unknown> | null,
	after: Record<string, unknown>,
): { before: Record<string, unknown> | null; after: Record<string, unknown> } {
	if (before === null) return { before: null, after: { id, ...after } };
	const beforeOut: Record<string, unknown> = {};
	const afterOut: Record<string, unknown> = {};
	for (const [key, value] of Object.entries(after)) {
		if (before[key] !== value) {
			beforeOut[key] = before[key];
			afterOut[key] = value;
		}
	}
	return { before: { id, ...beforeOut }, after: { id, ...afterOut } };
}

/**
 * A `changes` row `send_message`/`adjust_thread` wrote inside its own
 * transaction, captured for the post-commit push. `kind` here is the DB
 * vocabulary (`changes_kind_ck`); the wire `kind` is derived from it, never
 * the other way around.
 */
interface PushableChange {
	readonly id: string;
	readonly objectId: string;
	readonly kind: "created" | "changed" | "message";
	readonly actor: string;
	readonly before: Record<string, unknown> | null;
	readonly after: Record<string, unknown>;
	readonly at: string;
}

function wireKindFor(
	kind: PushableChange["kind"],
): "thread.created" | "thread.changed" | "thread.message" {
	return `thread.${kind}` as "thread.created" | "thread.changed" | "thread.message";
}

/**
 * `conversations` is a global topic any authenticated identity may subscribe
 * to — the message body may never ride it. Strip the payload, keep the
 * thread id, message id, sender and members. Applied
 * to BOTH `after` and (when present) `before` — an overwrite's `before`
 * carries the old payload just as `after` carries the new one, and it must
 * never ride this topic either.
 */
function redactMessageSideForConversations(
	side: Record<string, unknown>,
	threadId: string,
	senderId: string,
): Record<string, unknown> {
	const out: Record<string, unknown> = { threadId, messageId: side.messageId, senderId };
	if ("members" in side) out.members = side.members;
	return out;
}

/**
 * Post-commit push, once per `changes` row, on both `thread:<threadId>` and
 * `conversations` — the unchanged envelope `{type, topic, kind, data}`.
 * A no-op when `deps.wsPush` is absent (tests that don't need WS pushes,
 * per `app.ts`'s `WsPushTarget` doc comment).
 */
function redactThreadTitle(side: Record<string, unknown>): Record<string, unknown> {
	const { title: _title, ...rest } = side;
	return rest;
}

function pushChanges(
	deps: Pick<ThreadActionsDeps, "wsPush">,
	rows: readonly PushableChange[],
): void {
	if (!deps.wsPush) return;
	for (const row of rows) {
		const kind = wireKindFor(row.kind);
		const threadTopic = `thread:${row.objectId}`;
		deps.wsPush(threadTopic, {
			type: "update",
			topic: threadTopic,
			kind,
			data: {
				id: row.id,
				object: "thread",
				objectId: row.objectId,
				kind,
				actor: row.actor,
				before: row.before,
				after: row.after,
				at: row.at,
			},
		});
		const conversationsAfter =
			kind === "thread.message"
				? redactMessageSideForConversations(row.after, row.objectId, row.actor)
				: redactThreadTitle(row.after);
		const conversationsBefore =
			kind === "thread.message" && row.before !== null
				? redactMessageSideForConversations(row.before, row.objectId, row.actor)
				: row.before && redactThreadTitle(row.before);
		deps.wsPush("conversations", {
			type: "update",
			topic: "conversations",
			kind,
			data: {
				id: row.id,
				object: "thread",
				objectId: row.objectId,
				kind,
				actor: row.actor,
				before: conversationsBefore,
				after: conversationsAfter,
				at: row.at,
			},
		});
	}
}

/**
 * Post-commit, once per `changes` row this call appended — the SAME rows
 * `pushChanges` pushes over the socket — the idiom
 * thread and document use for the socket. `objectEvent` wants the raw
 * `changes`-row shape (JSON text); re-encoding `PushableChange`'s already
 * decoded `before`/`after` here keeps one canonical builder shared by every
 * module instead of a second one over decoded values.
 */
function emitObjectEvents(
	eventBus: ActionContext["eventBus"],
	rows: readonly PushableChange[],
	woke: readonly string[] = [],
): void {
	for (const row of rows) {
		const changesRow: ChangesRow = {
			id: row.id,
			object: "thread",
			objectId: row.objectId,
			kind: row.kind,
			actor: row.actor,
			before: row.before === null ? null : JSON.stringify(row.before),
			after: JSON.stringify(row.after),
			at: row.at,
		};
		eventBus.emit(objectEvent(changesRow, { woke }));
	}
}

export async function readableThreadRows<
	T extends { hostKind: string; hostId: string; participants: string },
>(
	ctx: { db: WriteExecutor; actor: string },
	readableDocumentIds: ThreadActionsDeps["readableDocumentIds"],
	page: readonly T[],
): Promise<T[]> {
	const ids = [...new Set(page.filter((r) => r.hostKind === "document").map((r) => r.hostId))];
	const docs =
		ids.length && ctx.actor !== SYSTEM_ACTOR_ID
			? await readableDocumentIds(ctx.db, ctx.actor, ids)
			: new Set<string>();
	return page.filter((row) =>
		canReadThread(ctx.actor, {
			hostKind: row.hostKind as HostKind,
			members: parseParticipants(row.participants),
			documentReadable: docs.has(row.hostId),
		}),
	);
}

async function canReadDocumentHost(
	deps: Pick<ThreadActionsDeps, "readableDocumentIds">,
	exec: WriteExecutor,
	actor: string,
	hostKind: string,
	hostId: string,
): Promise<boolean> {
	return (
		hostKind !== "document" ||
		(actor !== SYSTEM_ACTOR_ID &&
			(await deps.readableDocumentIds(exec, actor, [hostId])).has(hostId))
	);
}

function threadNotFound(id: string): Problem {
	return { code: "not_found", message: `Thread ${id} not found` };
}

type ThreadReadDeps = Pick<
	ThreadActionsDeps,
	"readableDocumentIds" | "taskTitles" | "searchDocuments"
> & { users: Pick<ThreadActionsDeps["users"], "listByIds"> };

async function findReadableThread(
	ctx: ActionContext,
	id: string,
	deps: Pick<ThreadReadDeps, "readableDocumentIds">,
) {
	const row = await store.findThread(ctx.db, { id, includeDeleted: false });
	if (
		row &&
		canReadThread(ctx.actor, {
			hostKind: row.hostKind as HostKind,
			members: parseParticipants(row.participants),
			documentReadable: await canReadDocumentHost(
				deps,
				ctx.db,
				ctx.actor,
				row.hostKind,
				row.hostId,
			),
		})
	)
		return row;
}

const readNotFound = {
	ok: false,
	problems: [{ code: "not_found", message: "Not found" }],
} as const;

type WindowInput = {
	id: string;
	around?: string;
	before?: store.MessageCursor;
	after?: store.MessageCursor;
	limit?: number;
};

function authorNameFor(senderId: string, users: ReadonlyMap<string, User>, actor: string): string {
	const user = users.get(senderId);
	if (user?.name.trim()) return user.name;
	if (senderId === SYSTEM_ACTOR_ID) return SYSTEM_ACTOR_NAME;
	return user?.ownerUserId === actor ? "Assistant" : "Unknown participant";
}

function displayMessage(
	row: Omit<MessageRow, "payload"> & {
		payload: string | null;
		huddle?: string | null;
		startedAt?: string | null;
		endedAt?: string | null;
		endedAtNull?: boolean;
	},
	ctx: ActionContext,
	users: ReadonlyMap<string, User>,
	preview: boolean,
) {
	const { clientKey, deletedAt: _deletedAt, ...fields } = messageFields(row);
	let payload: unknown = { redacted: true };
	let truncated = false;
	if (row.redactedAt === null && row.payload !== null) {
		if (preview) {
			let text = row.payload.slice(0, 2048);
			truncated = text.length < row.payload.length;
			if (truncated && /[\uD800-\uDBFF]$/.test(text)) text = text.slice(0, -1);
			payload = {
				text,
				...(row.huddle != null ? { huddle: row.huddle } : {}),
				...(row.type === "huddle"
					? {
							...(row.startedAt != null ? { startedAt: row.startedAt } : {}),
							...(row.endedAt != null
								? { endedAt: row.endedAt }
								: row.endedAtNull
									? { endedAt: null }
									: {}),
						}
					: {}),
			};
		} else {
			try {
				const original: unknown = JSON.parse(row.payload);
				if (!isRedactedPayload(original)) payload = original;
			} catch {
				payload = { text: "Message" };
			}
		}
	}
	return {
		...fields,
		authorName: authorNameFor(row.senderId, users, ctx.actor),
		...(ctx.actor === row.senderId ? { clientKey } : {}),
		payload,
		truncated,
	};
}

async function authorUsers(
	ctx: ActionContext,
	rows: readonly Pick<MessageRow, "senderId">[],
	deps: ThreadReadDeps,
) {
	const ids = [...new Set(rows.map((row) => row.senderId))];
	const users = ids.length ? await deps.users.listByIds(ctx.db, ids) : [];
	return new Map(users.map((user) => [user.id, user]));
}

type WindowView = {
	thread: { id: string; computedTitle: string };
	rows: ReturnType<typeof displayMessage>[];
	older: store.MessageCursor | null;
	newer: store.MessageCursor | null;
	headMessageId: string | null;
};

export async function readThreadWindow(
	ctx: ActionContext,
	input: WindowInput,
	deps: ThreadReadDeps,
): Promise<ActionResult<WindowView>> {
	const limit = input.limit ?? 40;
	if (
		[input.around, input.before, input.after].filter(Boolean).length > 1 ||
		!Number.isInteger(limit) ||
		limit < 1 ||
		limit > 80
	) {
		return {
			ok: false,
			problems: [{ code: "invalid_input", message: "Invalid window selector or limit" }],
		};
	}

	const thread = await findReadableThread(ctx, input.id, deps);
	if (!thread) return readNotFound;

	const window = await store.readMessageWindow(ctx.db, thread.id, input, limit);
	if (!window) {
		return {
			ok: false,
			problems: [{ code: "anchor_missing", message: "Message anchor not found" }],
		};
	}
	const [users, computedTitle] = await Promise.all([
		authorUsers(ctx, window.rows, deps),
		computeComputedTitle(ctx, thread, deps),
	]);
	return {
		ok: true,
		data: {
			...window,
			thread: { id: thread.id, computedTitle },
			rows: window.rows.map((row) => displayMessage(row, ctx, users, true)),
		},
	};
}

type ReadMessageInput =
	| { readonly threadId: string; readonly messageId: string; readonly clientKey?: never }
	| { readonly threadId: string; readonly clientKey: string; readonly messageId?: never };

function livePayload(raw: string): Record<string, unknown> | null {
	const p = parseJson(raw);
	return p && typeof p === "object" && !Array.isArray(p) && !isRedactedPayload(p)
		? (p as Record<string, unknown>)
		: null;
}

function resolutionSummary(row: Pick<MessageRow, "type" | "payload">): string | undefined {
	const payload = livePayload(row.payload);
	if (!payload) return;
	if (row.type === "answer") {
		if (typeof payload.option === "string" && payload.option.trim())
			return `Answered: ${payload.option}`;
		if (typeof payload.text === "string" && payload.text.trim()) return `Answered: ${payload.text}`;
	}
	if (row.type === "verdict") {
		if (payload.decision === "approve") return "Approved";
		if (payload.decision === "reject") {
			if (typeof payload.note === "string" && payload.note.trim()) {
				return `Rejected: ${payload.note}`;
			}
			return "Rejected";
		}
	}
}

export async function readMessage(
	ctx: ActionContext,
	input: ReadMessageInput,
	deps: ThreadReadDeps,
): Promise<
	ActionResult<{
		message: ReturnType<typeof displayMessage> | null;
		resolution?: { authorName: string; summary: string };
	}>
> {
	const hasMessageId = input.messageId !== undefined;
	const hasClientKey = input.clientKey !== undefined;
	const messageId = typeof input.messageId === "string" ? input.messageId : "";
	const clientKey = typeof input.clientKey === "string" ? input.clientKey : "";
	if (
		typeof input.threadId !== "string" ||
		!input.threadId ||
		hasMessageId === hasClientKey ||
		(hasMessageId && !messageId) ||
		(hasClientKey && !clientKey)
	) {
		return {
			ok: false,
			problems: [{ code: "invalid_input", message: "Choose either messageId or clientKey" }],
		};
	}
	const thread = await findReadableThread(ctx, input.threadId, deps);
	if (!thread) return readNotFound;
	const row = await store.findMessage(
		ctx.db,
		hasMessageId
			? { threadId: thread.id, id: messageId }
			: { threadId: thread.id, senderId: ctx.actor, clientKey },
	);
	if (!row) {
		return hasClientKey ? { ok: true, data: { message: null } } : readNotFound;
	}
	if (row.deletedAt !== null) return readNotFound;
	const resolutionType =
		row.type === "questionnaire" ? "answer" : row.type === "review" ? "verdict" : null;
	const reply =
		resolutionType && row.resolvedAt && row.redactedAt === null && livePayload(row.payload)
			? await store.findResolution(ctx.db, row, resolutionType)
			: undefined;
	const summary = reply && resolutionSummary(reply);
	const users = await authorUsers(ctx, reply && summary ? [row, reply] : [row], deps);
	const resolution =
		reply && summary
			? { authorName: authorNameFor(reply.senderId, users, ctx.actor), summary }
			: undefined;
	return {
		ok: true,
		data: { message: displayMessage(row, ctx, users, false), ...(resolution && { resolution }) },
	};
}

/** Join the run in the task transaction and publish the change after it commits. */
export async function addRunToThread(
	exec: WriteExecutor,
	ctx: Pick<ActionContext, "actor" | "now" | "eventBus">,
	threadId: string,
	runId: string,
	deps: Pick<ThreadActionsDeps, "changes" | "wsPush" | "readableDocumentIds">,
): Promise<ActionResult<() => void>> {
	const row = await store.findThreadForUpdate(exec, { id: threadId });
	const members = row ? parseParticipants(row.participants) : [];
	if (
		!row ||
		row.deletedAt !== null ||
		!canWriteThread(ctx.actor, {
			hostKind: row.hostKind as HostKind,
			members,
			documentReadable: await canReadDocumentHost(deps, exec, ctx.actor, row.hostKind, row.hostId),
		})
	) {
		return {
			ok: false,
			problems: [{ code: "not_found", message: `Thread ${threadId} not found` }],
		};
	}
	const nextMembers = [...members, runId];
	const change = {
		id: randomUUID(),
		objectId: threadId,
		kind: "changed" as const,
		actor: ctx.actor,
		before: { id: threadId, members },
		after: { id: threadId, members: nextMembers },
		at: ctx.now,
	};
	await store.updateThread(exec, threadId, { participants: JSON.stringify(nextMembers) });
	await deps.changes.appendChange(exec, {
		...change,
		object: "thread",
		before: JSON.stringify(change.before),
		after: JSON.stringify(change.after),
	});
	return {
		ok: true,
		data: () => {
			pushChanges(deps, [change]);
			emitObjectEvents(ctx.eventBus, [change]);
		},
	};
}

class VerdictRaceConflict extends Error {}
class MessageWriteConflict extends Error {
	constructor(readonly problems: readonly Problem[]) {
		super(problems[0]?.message);
	}
}
class HuddleAlreadyLive extends Error {}
class ThreadAccessRevoked extends Error {}
/** A refusal found inside a transaction, after a re-read under lock. */
class AdjustRefused extends Error {
	constructor(readonly problems: Problem[]) {
		super("adjust refused");
	}
}

export function createThreadActions(deps: ThreadActionsDeps): readonly Action[] {
	/** Assembles ThreadView from an already-permission-checked row — no guard here; `adjustThreadRun({id,deleted:true})` calls this directly because routing through `openThreadRun` would answer `not_found` for the row it just deleted. */
	async function assembleThreadView(
		ctx: ActionContext,
		row: Parameters<typeof rowToThread>[0],
	): Promise<ThreadView> {
		const members = parseParticipants(row.participants);
		const messageRows = await store.listMessages(ctx.db, {
			threadId: row.id,
			order: "createdAt",
			dir: "desc",
			tiebreakId: true,
		});
		const messages = messageRows.map(rowToMessage);
		const asks = messageRows.filter(
			(m) => m.deletedAt === null && (m.type === "review" || m.type === "questionnaire"),
		);
		const headMessageId =
			currentAsks(
				asks.filter((m) => m.resolvedAt === null),
				asks.filter((m) => m.type === "review"),
			)[0]?.id ?? null;

		const identityRows = await deps.users.listByIds(ctx.db, members);
		const identityById = new Map(identityRows.map((u) => [u.id, toIdentity(u)]));
		const memberIdentities = members.flatMap((id) => {
			const identity = identityById.get(id);
			return identity ? [identity] : [];
		});

		let hostTitle: string | null = null;
		if (row.hostKind === "document") {
			const hostResult = await deps.searchDocuments(ctx, { ids: [row.hostId] });
			hostTitle = hostResult.ok ? (hostResult.data[0]?.title ?? null) : null;
		}

		const computedTitle = await computeComputedTitle(ctx, row, deps);

		return {
			thread: rowToThread(row, computedTitle),
			members: memberIdentities,
			messages,
			headMessageId,
			hostTitle,
		};
	}

	// -----------------------------------------------------------------------
	// open_thread
	// -----------------------------------------------------------------------
	async function openThreadRun(
		ctx: ActionContext,
		input: OpenThreadInput,
	): Promise<{ ok: true; data: ThreadView } | { ok: false; problems: readonly Problem[] }> {
		const row = await findReadableThread(ctx, input.id, deps);
		if (!row) return { ok: false, problems: [threadNotFound(input.id)] };

		return { ok: true, data: await assembleThreadView(ctx, row) };
	}

	// -----------------------------------------------------------------------
	// search_threads
	// -----------------------------------------------------------------------
	async function activeAsks(db: HyperIdleDb, threadIds: readonly string[]) {
		const open = await store.listMessages(db, {
			threadIds: [...threadIds],
			types: ["review", "questionnaire"],
			unresolved: true,
			includeDeleted: false,
		});

		// A review is superseded when another review message names it as previousReviewId.
		// Load all review messages (resolved + unresolved) to find successors.
		const allReviews = open.some((m) => m.type === "review")
			? await store.listMessages(db, {
					threadIds: [...threadIds],
					types: ["review"],
					includeDeleted: false,
				})
			: [];
		return currentAsks(open, allReviews);
	}

	function currentAsks(open: MessageRow[], allReviews: MessageRow[]) {
		const openReviewIds = open.filter((m) => m.type === "review").map((m) => m.id);
		const successorPreviousIds = new Set(
			allReviews.flatMap((m) => {
				try {
					const p = JSON.parse(m.payload) as { previousReviewId?: unknown };
					return typeof p.previousReviewId === "string" ? [p.previousReviewId] : [];
				} catch {
					return [];
				}
			}),
		);
		const supersededIds = new Set(openReviewIds.filter((id) => successorPreviousIds.has(id)));

		// @lore: a review is superseded by a later verdict-bearing review from the same sender+thread+task; task scope keeps co-threaded tasks independent.
		for (const id of openReviewIds) {
			const m = allReviews.find((r) => r.id === id);
			if (m === undefined) continue;
			let mTaskId: string | null = null;
			try {
				const p = JSON.parse(m.payload) as { taskId?: unknown };
				mTaskId = typeof p.taskId === "string" ? p.taskId : null;
			} catch {
				// malformed payload — treat as no task
			}
			const isReplaced = allReviews.some((other) => {
				if (other.id === m.id) return false;
				if (other.threadId !== m.threadId) return false;
				if (other.senderId !== m.senderId) return false;
				if (other.createdAt <= m.createdAt) return false;
				if (other.resolvedAt === null) return false;
				let otherTaskId: string | null = null;
				try {
					const p = JSON.parse(other.payload) as { taskId?: unknown };
					otherTaskId = typeof p.taskId === "string" ? p.taskId : null;
				} catch {
					// malformed payload — treat as no task
				}
				return otherTaskId === mTaskId;
			});
			if (isReplaced) supersededIds.add(id);
		}

		return open.filter((m) => m.type !== "review" || !supersededIds.has(m.id));
	}

	/** Each thread's need for `viewer`, from its open questions and reviews — one query for all. */
	async function threadNeeds(
		ctx: ActionContext,
		viewer: string,
		threadIds: readonly string[],
	): Promise<Map<string, ThreadListRow["need"]>> {
		const active = await activeAsks(ctx.db, threadIds);
		const senders = await deps.users.listByIds(ctx.db, [...new Set(active.map((m) => m.senderId))]);
		const agents = new Set(senders.filter((u) => u.kind === "ai").map((u) => u.id));
		const byThread = new Map<string, typeof active>();
		for (const m of active) byThread.set(m.threadId, [...(byThread.get(m.threadId) ?? []), m]);
		return new Map(
			[...byThread].map(([id, msgs]) => [
				id,
				computeThreadNeed(
					viewer,
					msgs.map((m) => ({
						type: m.type,
						senderId: m.senderId,
						senderIsAgent: agents.has(m.senderId),
						...reviewerOf(m),
					})),
				),
			]),
		);
	}

	async function searchThreadsRun(
		ctx: ActionContext,
		input: SearchThreadsInput,
	): Promise<{ ok: true; data: ThreadListRow[] } | { ok: false; problems: readonly Problem[] }> {
		let rows: Awaited<ReturnType<typeof store.listThreads>>;
		const matches = new Map<string, string | null>();
		if (input.ids !== undefined) {
			rows =
				input.ids.length > 0
					? await store.listThreads(ctx.db, { ids: input.ids, includeDeleted: false })
					: [];
		} else if (input.host !== undefined) {
			rows = await store.listThreads(ctx.db, {
				host: input.host,
				order: "lastActive",
				includeDeleted: false,
			});
		} else if (input.text !== undefined) {
			const query = input.text;
			const textPattern = `%${input.text.replace(/[\\%_]/g, "\\$&")}%`;
			const appPattern = store.appSearchPattern(input.text);
			const limit = input.limit ?? 50;
			const batch = 50;
			let after: Parameters<typeof store.searchConversations>[5];
			let pendingTitle: string | null = null;
			while (matches.size < limit) {
				const candidates = await store.searchConversations(
					ctx.db,
					ctx.actor,
					textPattern,
					appPattern,
					batch,
					after,
				);
				const visible = new Set(
					(await readableThreadRows(ctx, deps.readableDocumentIds, candidates)).map(
						(row) => row.id,
					),
				);
				for (const row of candidates) {
					if (pendingTitle !== null && row.id !== pendingTitle) {
						matches.set(pendingTitle, null);
						pendingTitle = null;
						if (matches.size === limit) break;
					}
					if (!visible.has(row.id) || matches.has(row.id)) continue;
					const text = store.matchingDisplayText(row, query);
					if (text !== undefined) {
						if (pendingTitle === row.id) pendingTitle = null;
						matches.set(row.id, row.messageId);
						if (matches.size === limit) break;
					} else if (row.titleMatch) {
						if (row.messageId === null) {
							matches.set(row.id, null);
							if (matches.size === limit) break;
						} else {
							pendingTitle = row.id;
						}
					}
				}
				if (matches.size === limit) break;
				const last = candidates.at(-1);
				if (!last || candidates.length < batch) break;
				// Matched or unreadable threads have no more candidates to inspect.
				after = visible.has(last.id) && !matches.has(last.id) ? last : { ...last, messageId: null };
			}
			if (pendingTitle !== null && matches.size < limit) {
				matches.set(pendingTitle, null);
			}
			rows = matches.size
				? await store.listThreads(ctx.db, {
						ids: [...matches.keys()],
						order: "lastActive",
						includeDeleted: false,
					})
				: [];
		} else if (input.member !== undefined) {
			const probe = `%${JSON.stringify(input.member).replace(/[\\%_]/g, "\\$&")}%`;
			const raw = await store.listThreads(ctx.db, {
				participantProbe: probe,
				order: "lastActive",
				includeDeleted: false,
			});
			const member = input.member;
			rows = raw.filter((r) => parseParticipants(r.participants).includes(member));
		} else if (input.mine !== false) {
			// `mine` defaults to the sentence's own promise — "no parameter lists
			// the ones you are in" — so an empty `{}` input (mine `undefined`)
			// takes this branch exactly like `{mine:true}`; only an explicit
			// `mine:false` with no other filter falls through to `[]` below.
			const probe = `%${JSON.stringify(ctx.actor).replace(/[\\%_]/g, "\\$&")}%`;
			const raw = await store.listThreads(ctx.db, {
				participantProbe: probe,
				order: "lastActive",
				includeDeleted: false,
			});
			rows = raw.filter((r) => parseParticipants(r.participants).includes(ctx.actor));
		} else {
			rows = [];
		}

		const allowed = await readableThreadRows(ctx, deps.readableDocumentIds, rows);
		const readable =
			input.ids || input.host || input.limit === undefined
				? allowed
				: allowed.slice(0, input.limit);
		if (readable.length === 0) return { ok: true, data: [] };

		const threadIds = readable.map((r) => r.id);
		const needs = await threadNeeds(ctx, input.member ?? ctx.actor, threadIds);

		const lastMessageRows = await store.listLastMessagePerThread(ctx.db, threadIds);
		const lastMessageById = new Map(lastMessageRows.map((m) => [m.threadId, m]));

		const titles = await resolveThreadTitles(ctx.db, readable, ctx.actor, titleLookups(ctx, deps));

		const data: ThreadListRow[] = readable.map((row) => {
			const thread = rowToThread(row, titles.get(row.id) ?? "Untitled conversation");
			const last = lastMessageById.get(row.id);
			const said = last ? readPreview(last.payload, ctx.actor) : null;
			return {
				...thread,
				need: needs.get(row.id) ?? null,
				matchedMessageId: matches.get(row.id) ?? null,
				lastMessagePreview: said?.preview ?? null,
				lastSenderId: last?.senderId ?? null,
				mentionsYou: last !== undefined && last.senderId !== ctx.actor && (said?.mentions ?? false),
			};
		});
		return { ok: true, data };
	}

	// -----------------------------------------------------------------------
	// send_message
	// -----------------------------------------------------------------------
	async function sendMessageRun(
		ctx: ActionContext,
		input: SendMessageInput,
	): Promise<{ ok: true; data: SendMessageOutput } | { ok: false; problems: readonly Problem[] }> {
		// -- 1. pure invariants ---------------------------------------------
		// @lore: hasCallingThread — means "a session is calling", not caller.threadId != null; narrowing it blocks the sole-human fallback
		const pureProblems = sendMessageInvariants(input, {
			hasCallingThread: ctx.caller !== undefined,
		});
		if (pureProblems.length > 0) return { ok: false, problems: pureProblems };

		// -- 2. resolve the thread -------------------------------------------
		let threadId: string | undefined = input.threadId;
		let creatingThread:
			| { hostKind: HostKind; hostId: string; members: string[]; directKey?: string }
			| undefined;

		if (threadId === undefined && input.recipients !== undefined) {
			if (input.recipients.length === 1) {
				const recipientId = input.recipients[0] as string;
				const recipient = await deps.users.getUserById(ctx.db, recipientId);
				if (!recipient) {
					return {
						ok: false,
						problems: [
							{
								code: "recipient_not_found",
								message: `User ${recipientId} not found`,
								path: "recipients",
							},
						],
					};
				}
				// The direct thread's host must not depend on who
				// spoke first. When exactly one party is AI, that agent hosts the
				// thread — whether it is `ctx.actor` (a welcome message, or any
				// agent-initiated send) or `recipientId` (a human's first send) —
				// because the assistant overlay always finds its thread as
				// `search_threads({host:{kind:"agent", id: myAgentId}})`. Human↔human
				// and agent↔agent keep the recipient-decides shape: there is no
				// "the" agent to prefer when both or neither party is one.
				const actorUser = await deps.users.getUserById(ctx.db, ctx.actor);
				const actorIsAgent = actorUser?.kind === "ai";
				const recipientIsAgent = recipient.kind === "ai";
				let directHostKind: HostKind;
				let directHostId: string;
				if (actorIsAgent && !recipientIsAgent) {
					directHostKind = "agent";
					directHostId = ctx.actor;
				} else if (recipientIsAgent && !actorIsAgent) {
					directHostKind = "agent";
					directHostId = recipientId;
				} else {
					directHostKind = recipientIsAgent ? "agent" : "user";
					directHostId = recipientId;
				}
				const directKey = `${[ctx.actor, recipientId].sort().join(":")}:${directHostKind}`;
				const existing = await store.findThread(ctx.db, { directKey });
				if (existing) {
					threadId = existing.id;
				} else {
					creatingThread = {
						hostKind: directHostKind,
						hostId: directHostId,
						members: [ctx.actor, recipientId],
						directKey,
					};
				}
			} else {
				for (const recipientId of input.recipients) {
					const recipient = await deps.users.getUserById(ctx.db, recipientId);
					if (!recipient) {
						return {
							ok: false,
							problems: [
								{
									code: "recipient_not_found",
									message: `User ${recipientId} not found`,
									path: "recipients",
								},
							],
						};
					}
				}
				creatingThread = {
					hostKind: "user",
					hostId: ctx.actor,
					members: [...new Set([ctx.actor, ...input.recipients])],
				};
			}
		} else if (threadId === undefined && ctx.caller?.threadId != null) {
			threadId = ctx.caller.threadId;
		} else if (threadId === undefined && ctx.caller !== undefined) {
			const human = await deps.users.soleHumanForAgent(ctx.db, ctx.actor);
			if (!human) {
				return {
					ok: false,
					problems: [
						{
							code: "no_reply_recipient",
							message: "No thread, no recipients, and no human to reply to.",
						},
					],
				};
			}
			// This fallback only runs when a session is calling
			// (`ctx.caller !== undefined`), so `ctx.actor` is always the agent and
			// `human` is never one — the host is the agent, matching the
			// single-recipient rule above.
			const directKey = `${[ctx.actor, human.id].sort().join(":")}:agent`;
			const existing = await store.findThread(ctx.db, { directKey });
			if (existing) {
				threadId = existing.id;
			} else {
				creatingThread = {
					hostKind: "agent",
					hostId: ctx.actor,
					members: [ctx.actor, human.id],
					directKey,
				};
			}
		}

		if (threadId === undefined && creatingThread === undefined) {
			return {
				ok: false,
				problems: [{ code: "no_reply_recipient", message: "No thread, no recipients." }],
			};
		}

		const now = ctx.now;
		const messageId = input.messageId ?? randomUUID();
		const clientKey = input.clientKey ?? randomUUID();
		const body = messageBodyOf(input);
		// Resolve the review's taskId: from the session (task run) or from caller input (conversation turn).
		// @lore: session callers (agents) without a taskId are refused — every review must live on a task
		let reviewTaskId: string | null = null;
		if (body.type === "review") {
			const rawTaskId =
				ctx.caller?.taskId || (input.review as { taskId?: string } | undefined)?.taskId;
			reviewTaskId = rawTaskId && rawTaskId.trim() !== "" ? rawTaskId : null;
			if (ctx.caller !== undefined && reviewTaskId === null) {
				return {
					ok: false,
					problems: [
						{
							code: "review_requires_task",
							message:
								"A review belongs to a task. Create the task first (edit_task), do the work on it, then send the review with its taskId.",
						},
					],
				};
			}
			if (reviewTaskId !== null) {
				body.payload = { ...body.payload, taskId: reviewTaskId };
			}
			// A reviewer that is not a user leaves a review nobody in the app can answer.
			const reviewer = input.review?.reviewer;
			const reviewerRow =
				reviewer !== undefined ? await deps.users.getUserById(ctx.db, reviewer) : undefined;
			// Only a human may give a verdict, so a review addressed to an agent would wait forever.
			if (reviewerRow && reviewerRow.kind !== "human") {
				return {
					ok: false,
					problems: [
						{
							code: "reviewer_not_human",
							message: `${reviewerRow.name} is an agent and cannot give a verdict. Address the review to a person — or leave reviewer out so anyone in the thread can review it.`,
							path: "review.reviewer",
						},
					],
				};
			}
			if (reviewer !== undefined && !reviewerRow) {
				return {
					ok: false,
					problems: [
						{
							code: "reviewer_not_found",
							message: `No user has the id "${reviewer}". Pass the reviewer's user id, not their name — or leave reviewer out so anyone in the thread can review it.`,
							path: "review.reviewer",
						},
					],
				};
			}
		}
		if (body.type === "huddle") {
			const huddlePayload: HuddlePayload = {
				startedAt: ctx.now,
				endedAt: null,
				people: [{ id: ctx.actor, joinedAt: ctx.now, leftAt: null }],
			};
			body.payload = huddlePayload as unknown as Record<string, unknown>;
		}

		let threadRow: Awaited<ReturnType<typeof store.findThread>> | undefined;
		let currentMembers: string[] = creatingThread?.members ?? [];
		let existingMessageRow: Awaited<ReturnType<typeof store.findMessage>> | undefined;
		let resolvesMessageRow: Awaited<ReturnType<typeof store.findMessage>> | undefined;
		let mentionedIds: string[] = [];
		let finalMembers: string[] = [];
		let membersChanged = false;
		let resolvedAtBefore: string | null = null;
		let resolvedAtAfter: string | null = null;
		const pushRows: PushableChange[] = [];
		const nudges: (() => void)[] = [];
		let woken: readonly string[] = [];
		let asker: string | null = null;

		// Recomputed once: `creatingThread` is either a group-thread create
		// (no `directKey`, no dedup) or a direct-thread create, whose `INSERT
		// … ON CONFLICT DO NOTHING` inside step 5's transaction may find the
		// pair already has one and switch `effectiveThreadId` to the winner's
		// id — see step 5.
		const newThreadId = creatingThread ? randomUUID() : undefined;
		const resolvedThreadId = threadId ?? newThreadId;
		if (resolvedThreadId === undefined) {
			return {
				ok: false,
				problems: [{ code: "no_reply_recipient", message: "No thread, no recipients." }],
			};
		}
		let effectiveThreadId = resolvedThreadId;

		// Authorize before looking up a previous send.
		if (threadId !== undefined) {
			threadRow = await store.findThread(ctx.db, { id: threadId });
			if (!threadRow)
				return {
					ok: false,
					problems: [{ code: "not_found", message: `Thread ${threadId} not found` }],
				};
			currentMembers = parseParticipants(threadRow.participants);
			const documentReadable = await canReadDocumentHost(
				deps,
				ctx.db,
				ctx.actor,
				threadRow.hostKind,
				threadRow.hostId,
			);
			if (
				!canPostToThread(ctx.actor, {
					hostKind: threadRow.hostKind as HostKind,
					members: currentMembers,
					documentReadable,
				})
			) {
				return {
					ok: false,
					problems: [
						threadRow.hostKind === "document"
							? threadNotFound(threadId)
							: { code: "not_a_member", message: "You are not a member of this thread." },
					],
				};
			}
			if (threadRow.deletedAt !== null) {
				return {
					ok: false,
					problems: [{ code: "thread_deleted", message: "This thread was deleted." }],
				};
			}
		}

		// Only compare client-supplied fields when replaying a stored send.
		async function findReplay(exec: HyperIdleDb, id: string) {
			if (input.messageId !== undefined || input.clientKey === undefined) return;
			const existing = await store.findMessage(exec, {
				threadId: id,
				senderId: ctx.actor,
				clientKey: input.clientKey,
			});
			if (!existing) return;
			const candidate = messageBodyOf(input);
			if (candidate.type === "review" && reviewTaskId !== null) {
				candidate.payload = { ...candidate.payload, taskId: reviewTaskId };
			}
			const parsed = parseJson(existing.payload);
			const stored =
				parsed && typeof parsed === "object" && !Array.isArray(parsed)
					? { ...(parsed as Record<string, unknown>) }
					: null;
			const effect =
				existing.type === "verdict" && stored
					? verdictEffectSchema.safeParse(stored.verdictEffect).data
					: undefined;
			let samePayload = false;
			if (existing.type === candidate.type && stored) {
				if (candidate.type === "verdict" && !isRedactedPayload(stored)) {
					delete stored.verdictEffect;
					const normalized = {
						decision: stored.decision,
						resolvesMessageId: stored.resolvesMessageId,
						...(stored.note !== undefined ? { note: stored.note } : {}),
					};
					samePayload =
						Object.keys(stored).length === Object.keys(normalized).length &&
						JSON.stringify(normalized) === JSON.stringify(candidate.payload);
				} else if (candidate.type !== "verdict") {
					if (candidate.type === "plain") {
						delete stored.huddle;
						if (
							input.refs === undefined &&
							Array.isArray(stored.refs) &&
							stored.refs.every((ref) => ref?.kind === "mention")
						) {
							delete stored.refs;
						}
					}
					samePayload = JSON.stringify(stored) === JSON.stringify(candidate.payload);
				}
			}
			if (samePayload) {
				return {
					ok: true as const,
					existing,
					...(effect === undefined ? {} : { verdictEffect: effect }),
				};
			}
			return {
				ok: false as const,
				problems: [
					{
						code: "idempotency_conflict",
						message: "clientKey already used with a different payload",
					},
				],
			};
		}

		async function formatReplay(
			row: NonNullable<Awaited<ReturnType<typeof store.findThread>>>,
			match: NonNullable<Awaited<ReturnType<typeof findReplay>>>,
		): Promise<ActionResult<SendMessageOutput>> {
			if (!match.ok) return match;
			const computedTitle = await computeComputedTitle(ctx, row, deps);
			return {
				ok: true,
				data: {
					message: rowToMessage(match.existing),
					...(match.verdictEffect === undefined ? {} : { verdictEffect: match.verdictEffect }),
					thread: rowToThread(row, computedTitle),
				},
			};
		}

		if (threadRow) {
			const prior = await findReplay(ctx.db, threadRow.id);
			if (prior) return formatReplay(threadRow, prior);
		}

		// -- 4. server invariants ---------------------------------------------

		const canEditMessage = (row: MessageRow) =>
			body.type === "plain" &&
			(row.type === "plain" || (row.type === "review" && row.resolvedAt === null));

		if (input.messageId !== undefined) {
			existingMessageRow = await store.findMessage(ctx.db, { id: input.messageId });
			if (!existingMessageRow || existingMessageRow.threadId !== threadId) {
				return {
					ok: false,
					problems: [
						{ code: "not_found", message: `Message ${input.messageId} not found in this thread` },
					],
				};
			}
			if (existingMessageRow.senderId !== ctx.actor) {
				return {
					ok: false,
					problems: [{ code: "not_your_message", message: "Only the author can edit a message." }],
				};
			}
			if (isUnavailableMessage(existingMessageRow)) {
				return { ok: false, problems: [MESSAGE_CHANGED_PROBLEM] };
			}
			if (!canEditMessage(existingMessageRow)) {
				return {
					ok: false,
					problems: [
						{ code: "message_immutable", message: "This submitted message cannot be edited." },
					],
				};
			}
		}

		if (input.review?.producedItemId !== undefined && ctx.caller?.taskId) {
			const producedResult = await deps.searchDocuments(ctx, {
				ids: [input.review.producedItemId],
			});
			const produced = producedResult.ok ? producedResult.data[0] : undefined;
			if (produced?.parentKind !== "task" || produced.parentId !== ctx.caller.taskId) {
				return {
					ok: false,
					problems: [
						{
							code: "produced_item_not_owned",
							message: "The produced item is not parented to this task.",
						},
					],
				};
			}
		}

		const reviewProblems = await reviewLinkProblems(ctx, input, threadId);
		if (reviewProblems.length > 0) return { ok: false, problems: reviewProblems };
		const textProblems = await documentTextProblems(ctx, input, threadRow);
		if (textProblems.length > 0) return { ok: false, problems: textProblems };

		if (body.type === "huddle" && threadRow) {
			const actor = await deps.users.getUserById(ctx.db, ctx.actor);
			if (actor?.kind !== "human") {
				return {
					ok: false,
					problems: [{ code: "huddle_not_human", message: "Only a human may start a huddle." }],
				};
			}
			const identityRows = await deps.users.listByIds(ctx.db, currentMembers);
			const otherHumans = identityRows.filter((u) => u.id !== ctx.actor && u.kind === "human");
			if (otherHumans.length === 0) {
				return {
					ok: false,
					problems: [
						{
							code: "huddle_no_other_human",
							message: "A huddle requires at least one other human member.",
						},
					],
				};
			}
		}

		const resolvesMessageId = (input.verdict ?? input.answer)?.resolvesMessageId;
		if (resolvesMessageId !== undefined) {
			resolvesMessageRow = await store.findMessage(ctx.db, { id: resolvesMessageId });
			if (!resolvesMessageRow) {
				return {
					ok: false,
					problems: [
						{ code: "not_found", message: "The message this reply resolves was not found." },
					],
				};
			}
			if (input.verdict !== undefined) {
				const sender = await deps.users.getUserById(ctx.db, ctx.actor);
				if (sender?.kind !== "human") {
					return {
						ok: false,
						problems: [{ code: "verdict_not_human", message: "Only a human may give a verdict." }],
					};
				}
				if (resolvesMessageRow.senderId === ctx.actor) {
					return {
						ok: false,
						problems: [{ code: "verdict_self", message: "You cannot verdict your own review." }],
					};
				}
			}
			if (resolvesMessageRow.threadId !== effectiveThreadId) {
				return {
					ok: false,
					problems: [
						{
							code: "verdict_foreign_review",
							message: "That message lives in a different thread.",
						},
					],
				};
			}
			if (isUnavailableMessage(resolvesMessageRow)) {
				return { ok: false, problems: [MESSAGE_CHANGED_PROBLEM] };
			}
			const resolveProblems = resolvesMessageInvariants(input, {
				type: resolvesMessageRow.type,
				payload: parseJson(resolvesMessageRow.payload),
			});
			if (resolveProblems.length > 0) return { ok: false, problems: resolveProblems };
		}

		const linkedTask = (row: MessageRow | undefined) => {
			if (row?.type !== "review" || isUnavailableMessage(row)) return null;
			const parsed = parseJson(row.payload) as { taskId?: unknown } | null;
			return typeof parsed?.taskId === "string" && parsed.taskId.trim() !== ""
				? parsed.taskId
				: null;
		};
		const withdrawal = existingMessageRow?.type === "review" && body.type === "plain";
		const taskId = input.verdict
			? linkedTask(resolvesMessageRow)
			: withdrawal
				? linkedTask(existingMessageRow)
				: body.type === "review" && !existingMessageRow
					? reviewTaskId
					: null;
		const decision = input.verdict?.decision;
		let verdictEffect: SendMessageOutput["verdictEffect"];
		let agentResumes = false;

		// -- 5. inside one transaction -----------------------------------------
		mentionedIds = [];
		finalMembers = currentMembers;
		resolvedAtBefore = threadRow?.resolvedAt ?? null;
		resolvedAtAfter = resolvedAtBefore;

		try {
			const prior = await ctx.db.transaction(async (tx) => {
				// Task edits and run assignment take the task lock before the thread lock.
				const staged = taskId === null ? undefined : await deps.stageReview(tx, ctx, taskId);
				if (creatingThread) {
					const values: NewThread = {
						id: newThreadId as string,
						hostKind: creatingThread.hostKind,
						hostId: creatingThread.hostId,
						initiatorId: ctx.actor,
						participants: JSON.stringify(creatingThread.members),
						directKey: creatingThread.directKey,
						pinned: false,
						lastActiveAt: now,
						createdAt: now,
					};
					// @lore: direct INSERT ON CONFLICT (direct_key) DO NOTHING; READ COMMITTED waits on concurrent insert until winner commits; group-thread always creates
					const created =
						values.directKey !== undefined
							? (await store.insertDirectThread(
									tx as HyperIdleDb,
									values as NewThread & { directKey: string },
								)) !== undefined
							: await store.insertThread(tx as HyperIdleDb, values).then(() => true);

					if (created) {
						const createdChangeId = randomUUID();
						const createdAfter = {
							id: values.id,
							hostKind: values.hostKind,
							hostId: values.hostId,
							initiatorId: values.initiatorId,
							members: creatingThread.members,
							title: null,
							pinned: false,
							createdAt: now,
						};
						await deps.changes.appendChange(tx, {
							id: createdChangeId,
							object: "thread",
							objectId: values.id,
							kind: "created",
							actor: ctx.actor,
							before: null,
							after: JSON.stringify(createdAfter),
							at: now,
						});
						pushRows.push({
							id: createdChangeId,
							objectId: values.id,
							kind: "created",
							actor: ctx.actor,
							before: null,
							after: createdAfter,
							at: now,
						});
						finalMembers = creatingThread.members;
					} else {
						// Someone else won the pair — join the send into their
						// thread instead, same as any other existing-thread send.
						const winnerRow = await store.findThreadForUpdate(tx as HyperIdleDb, {
							directKey: creatingThread.directKey as string,
						});
						if (winnerRow) {
							if (winnerRow.deletedAt !== null) throw new ThreadAccessRevoked();
							threadRow = winnerRow;
							effectiveThreadId = winnerRow.id;
							resolvedAtBefore = winnerRow.resolvedAt;
							resolvedAtAfter = resolvedAtBefore;
							finalMembers = parseParticipants(winnerRow.participants);
						} else {
							finalMembers = creatingThread.members;
						}
						creatingThread = undefined;
					}
				} else if (threadRow) {
					// @lore: join-on-post race — lock thread row before computing membership; concurrent non-members must not read stale snapshot; lock serialises second tx
					const lockedRow = await store.findThreadForUpdate(tx as HyperIdleDb, {
						id: effectiveThreadId,
					});
					if (!lockedRow || lockedRow.deletedAt !== null) throw new ThreadAccessRevoked();
					threadRow = lockedRow;
					resolvedAtBefore = lockedRow.resolvedAt;
					resolvedAtAfter = resolvedAtBefore;
					finalMembers = parseParticipants(lockedRow.participants);
					// Under the thread's lock, so two people pressing Huddle at once start one.
					if (
						body.type === "huddle" &&
						(await store.findLiveHuddleForThread(tx as HyperIdleDb, effectiveThreadId)) !==
							undefined
					)
						throw new HuddleAlreadyLive();
				}

				// join the sender on a host-scoped thread it is not yet a member of.
				const hostKind = (creatingThread?.hostKind ?? threadRow?.hostKind) as HostKind;
				const hostId = creatingThread?.hostId ?? threadRow?.hostId;
				const documentReadable =
					hostId !== undefined &&
					(await canReadDocumentHost(deps, tx, ctx.actor, hostKind, hostId));
				const access = { hostKind, members: finalMembers, documentReadable };
				if (threadRow && !canPostToThread(ctx.actor, access)) throw new ThreadAccessRevoked();
				const writeCtx = { ...ctx, db: tx as HyperIdleDb };
				if (threadRow) {
					const prior = await findReplay(writeCtx.db, threadRow.id);
					if (prior) return { prior, threadRow };
				}
				const recheck = async (snapshot: MessageRow) => {
					const row = await store.findMessage(writeCtx.db, { id: snapshot.id }, true);
					if (
						!row ||
						row.threadId !== effectiveThreadId ||
						row.senderId !== snapshot.senderId ||
						row.type !== snapshot.type ||
						isUnavailableMessage(row) ||
						linkedTask(row) !== linkedTask(snapshot)
					) {
						throw new MessageWriteConflict([MESSAGE_CHANGED_PROBLEM]);
					}
					return row;
				};
				if (existingMessageRow) {
					existingMessageRow = await recheck(existingMessageRow);
					if (!canEditMessage(existingMessageRow)) {
						throw new MessageWriteConflict([
							{ code: "message_immutable", message: "This submitted message cannot be edited." },
						]);
					}
				}
				if (resolvesMessageRow) {
					resolvesMessageRow = await recheck(resolvesMessageRow);
					if (resolvesMessageRow.resolvedAt !== null) throw new VerdictRaceConflict();
					const problems = resolvesMessageInvariants(input, {
						type: resolvesMessageRow.type,
						payload: parseJson(resolvesMessageRow.payload),
					});
					if (problems.length) throw new MessageWriteConflict(problems);
					if (decision) {
						const sender = await deps.users.getUserById(tx, ctx.actor);
						if (sender?.kind !== "human") {
							throw new MessageWriteConflict([
								{ code: "verdict_not_human", message: "Only a human may give a verdict." },
							]);
						}
						verdictEffect = !staged
							? "standalone"
							: staged.currentId === resolvesMessageRow.id
								? "current"
								: "historical";
						body.payload = { ...body.payload, verdictEffect };
					}
				}
				const links = await reviewLinkProblems(writeCtx, input, effectiveThreadId);
				if (links.length) throw new MessageWriteConflict(links);

				if (
					!finalMembers.includes(ctx.actor) &&
					ctx.actor !== SYSTEM_ACTOR_ID &&
					canReadThread(ctx.actor, access)
				) {
					finalMembers = [...finalMembers, ctx.actor];
					membersChanged = true;
				}

				// An app's page is code: an "@media" in its styles names nobody.
				if (body.type === "plain" && input.format !== "html") {
					const text = (body.payload as { text: string }).text;
					const {
						refs,
						programMentions,
						newParticipantIds,
						mentionedIds: resolvedMentionedIds,
					} = await resolveMentionsForMessage(
						tx as HyperIdleDb,
						text,
						(body.payload as { refs?: never[] }).refs ?? [],
						finalMembers,
						ctx.actor,
						{ listEveryone: (d) => deps.users.listEveryone(d) },
						ctx.internal === true &&
							ctx.actor === SYSTEM_ACTOR_ID &&
							input.refs?.some((ref) => ref.kind === "mention") === true,
					);
					const runIdsByRef = new Map<(typeof refs)[number], string>();
					const retiredRunIds = new Set<string>();
					if (programMentions.length > 0) {
						const sender = await deps.users.getUserById(tx, ctx.actor);
						const ownerId = sender?.kind === "human" ? sender.id : (sender?.ownerUserId ?? null);
						const teamId = hostKind === "team" ? hostId : sender?.teamIds[0];
						const existingMembers = await deps.users.listByIds(tx, finalMembers);
						const hostDiscipline =
							hostKind === "agent" && hostId
								? (await deps.users.getUserById(tx, hostId))?.discipline
								: undefined;
						for (const { ref, program, discipline } of programMentions) {
							for (const member of existingMembers) {
								if (
									member.run &&
									member.program === program &&
									member.ownerUserId === ownerId &&
									member.status === "active"
								) {
									await deps.users.retireRun(tx, member.id);
									retiredRunIds.add(member.id);
								}
							}
							const runId = randomUUID();
							await deps.users.createRun(tx, {
								id: runId,
								teamId,
								actorId: ctx.actor,
								program,
								discipline: discipline ?? hostDiscipline ?? null,
								...(hostKind === "document" && hostId ? { sourceDocumentId: hostId } : {}),
								now,
							});
							runIdsByRef.set(ref, runId);
						}
					}

					const runIds = [...runIdsByRef.values()];
					// @lore: wake reads every resolved mention (including existing member) — membership only grows for NEW ones.
					mentionedIds.push(
						...resolvedMentionedIds.filter((id) => !retiredRunIds.has(id)),
						...runIds,
					);
					if (newParticipantIds.length > 0 || runIds.length > 0) {
						finalMembers = [...new Set([...finalMembers, ...newParticipantIds, ...runIds])];
						membersChanged = true;
					}
					if (refs.length > 0) {
						body.payload = {
							...(body.payload as Record<string, unknown>),
							refs: refs.map((ref) => {
								const runId = runIdsByRef.get(ref);
								return runId ? { ...ref, identityId: runId } : ref;
							}),
						};
					}

					// Stamp the live huddle's id onto plain messages so they can be folded in the timeline.
					const liveHuddle = await store.findLiveHuddleForThread(
						tx as HyperIdleDb,
						effectiveThreadId,
					);
					if (liveHuddle !== undefined) {
						body.payload = { ...(body.payload as Record<string, unknown>), huddle: liveHuddle.id };
					}
				}

				if (membersChanged) {
					await store.updateThread(tx as HyperIdleDb, effectiveThreadId, {
						participants: JSON.stringify(finalMembers),
					});
				}

				let messageBefore: Record<string, unknown> | null = null;
				if (existingMessageRow) {
					messageBefore = {
						messageId: existingMessageRow.id,
						type: existingMessageRow.type,
						payload: JSON.parse(existingMessageRow.payload),
					};
					await store.updateMessage(tx as HyperIdleDb, messageId, {
						type: body.type,
						payload: JSON.stringify(body.payload),
					});
				} else {
					const values: NewMessage = {
						id: messageId,
						senderId: ctx.actor,
						threadId: effectiveThreadId,
						type: body.type,
						payload: JSON.stringify(body.payload),
						clientKey,
						createdAt: now,
					};
					await store.insertMessage(tx as HyperIdleDb, values);
				}

				if (resolvesMessageRow) {
					const updated = await store.resolveMessageIfUnresolved(
						tx as HyperIdleDb,
						resolvesMessageRow.id,
						now,
					);
					if (updated.length === 0) throw new VerdictRaceConflict();
					if (verdictEffect !== "historical") {
						const resolved =
							decision !== "reject" &&
							(await activeAsks(tx as HyperIdleDb, [effectiveThreadId])).length === 0;
						resolvedAtAfter = resolved ? now : null;
					}
				} else {
					resolvedAtAfter = null;
				}
				await store.updateThread(tx as HyperIdleDb, effectiveThreadId, {
					resolvedAt: resolvedAtAfter,
					lastActiveAt: now,
				});

				// An overwrite's `after.clientKey` is the message's OWN stored key
				// (`updateMessage` never touches that column) — never a fresh one
				// minted just to fill this field.
				const messageAfter: Record<string, unknown> = {
					messageId,
					type: body.type,
					payload: body.payload,
					clientKey: existingMessageRow?.clientKey ?? clientKey,
					createdAt: now,
				};
				if (membersChanged) messageAfter.members = finalMembers;
				const messageChangeId = randomUUID();
				await deps.changes.appendChange(tx, {
					id: messageChangeId,
					object: "thread",
					objectId: effectiveThreadId,
					kind: "message",
					actor: ctx.actor,
					before: messageBefore ? JSON.stringify(messageBefore) : null,
					after: JSON.stringify(messageAfter),
					at: now,
				});
				pushRows.push({
					id: messageChangeId,
					objectId: effectiveThreadId,
					kind: "message",
					actor: ctx.actor,
					before: messageBefore,
					after: messageAfter,
					at: now,
				});

				if (resolvedAtAfter !== resolvedAtBefore) {
					const { before, after } = diffFields(
						effectiveThreadId,
						{ resolvedAt: resolvedAtBefore },
						{ resolvedAt: resolvedAtAfter },
					);
					const resolveAfter = { ...after, lastActiveAt: now };
					const resolveChangeId = randomUUID();
					await deps.changes.appendChange(tx, {
						id: resolveChangeId,
						object: "thread",
						objectId: effectiveThreadId,
						kind: "changed",
						actor: ctx.actor,
						before: JSON.stringify(before),
						after: JSON.stringify(resolveAfter),
						at: now,
					});
					pushRows.push({
						id: resolveChangeId,
						objectId: effectiveThreadId,
						kind: "changed",
						actor: ctx.actor,
						before,
						after: resolveAfter,
						at: now,
					});
				}
				// Huddle messages never wake agents — they are not work requests.
				if (finalMembers.length > 0 && body.type !== "huddle" && verdictEffect !== "historical") {
					const identityRows = await deps.users.listByIds(tx, finalMembers);
					const isAgent = (id: string) => identityRows.some((u) => u.id === id && u.kind === "ai");
					woken = agentsToWake({
						members: finalMembers,
						senderId: ctx.actor,
						mentionedIds,
						askedByIds: await askedBy(tx, effectiveThreadId, ctx.actor),
						isAgent,
					});
				}
				asker = verdictEffect === "historical" ? null : (resolvesMessageRow?.senderId ?? null);
				if (threadRow?.hostKind === "document") {
					const hostId = threadRow.hostId;
					const checks = await Promise.all(
						[...new Set(asker === null ? woken : [...woken, asker])].map(
							async (id) =>
								[id, await canReadDocumentHost(deps, tx, id, "document", hostId)] as const,
						),
					);
					const eligible = new Set(checks.filter(([, allowed]) => allowed).map(([id]) => id));
					woken = woken.filter((id) => eligible.has(id));
					if (asker !== null && !eligible.has(asker)) asker = null;
				}
				if (asker !== null && resolvesMessageRow) {
					const nudge = await deps.stageMessage(
						tx,
						{
							userId: asker,
							reason: "review_answered",
							key: `review:${resolvesMessageRow.id}`,
							objectId: resolvesMessageRow.id,
							changeId: messageChangeId,
						},
						now,
						verdictEffect === "current" ? (taskId ?? undefined) : undefined,
					);
					agentResumes = nudge !== false;
					if (nudge) nudges.push(nudge);
				}
				for (const agentId of woken) {
					if (agentId === asker && agentResumes) continue;
					const nudge = await deps.stageMessage(
						tx,
						{
							userId: agentId,
							reason: "message",
							key: `message:${messageId}`,
							objectId: effectiveThreadId,
							changeId: messageChangeId,
						},
						now,
					);
					if (nudge) nudges.push(nudge);
				}
				if (staged) {
					const applied =
						decision && verdictEffect === "current" && resolvesMessageRow
							? await staged.apply(resolvesMessageRow.id, decision, agentResumes)
							: withdrawal && staged.currentId === messageId
								? await staged.apply(messageId, "withdraw", false)
								: body.type === "review" && !existingMessageRow
									? await staged.apply(messageId, "submit", false)
									: undefined;
					if (applied) {
						if (!applied.ok) throw new MessageWriteConflict(applied.problems);
						nudges.push(applied.data);
					}
				}
			});
			if (prior) return formatReplay(prior.threadRow, prior.prior);
		} catch (e) {
			if (e instanceof MessageWriteConflict) return { ok: false, problems: e.problems };
			if (e instanceof ThreadAccessRevoked) {
				return { ok: false, problems: [threadNotFound(effectiveThreadId)] };
			}
			if (e instanceof VerdictRaceConflict) {
				return {
					ok: false,
					problems: [{ code: "verdict_race", message: "This review was already resolved." }],
				};
			}
			if (e instanceof HuddleAlreadyLive) {
				return {
					ok: false,
					problems: [
						{
							code: "huddle_already_live",
							message: "A huddle is already active in this thread. Join it instead.",
						},
					],
				};
			}
			throw e;
		}

		// -- 6. after commit -----------------------------------------------------

		const woke = asker === null ? woken : [...new Set([...woken, asker])];

		// Every row this call appended is one object event;
		// `pushRows` already carries them all: the message,
		// the create (if any) and the resolve/reopen (if any).
		emitObjectEvents(ctx.eventBus, pushRows, woke);
		for (const nudge of nudges) nudge();

		pushChanges(deps, pushRows);

		const finalThreadRow = await store.findThread(ctx.db, { id: effectiveThreadId });
		if (!finalThreadRow)
			return {
				ok: false,
				problems: [{ code: "not_found", message: "Thread missing after write" }],
			};
		const finalMessageRow = await store.findMessage(ctx.db, { id: messageId });
		if (!finalMessageRow)
			return {
				ok: false,
				problems: [{ code: "not_found", message: "Message missing after write" }],
			};
		const computedTitle = await computeComputedTitle(ctx, finalThreadRow, deps);
		return {
			ok: true,
			data: {
				message: rowToMessage(finalMessageRow),
				...(verdictEffect === undefined ? {} : { verdictEffect }),
				thread: rowToThread(finalThreadRow, computedTitle),
			},
		};
	}

	/**
	 * A comment with no review points at the text of the document the thread is about, so the
	 * thread must be a document's and the stretch must lie inside that document's text.
	 */
	async function documentTextProblems(
		ctx: ActionContext,
		input: SendMessageInput,
		threadRow: { readonly hostKind: string; readonly hostId: string } | undefined,
	): Promise<Problem[]> {
		const anchor = input.anchor;
		if (anchor === undefined || anchor.review !== undefined) return [];
		const found =
			threadRow?.hostKind === "document"
				? await deps.searchDocuments(ctx, { ids: [threadRow.hostId] })
				: undefined;
		const doc = found?.ok ? found.data[0] : undefined;
		if (!doc)
			return [
				{
					code: "anchor_needs_review",
					message:
						"A comment points at a part of a review, or at the text of the document this conversation is about.",
					path: "anchor",
				},
			];
		return documentAnchorProblems(anchor, doc);
	}

	/**
	 * What `adjust_thread` does to one message: resolve or reopen the comment it starts, or settle
	 * the change it proposes — once, by anyone who can write the thread.
	 */
	async function adjustMessage(
		ctx: ActionContext,
		threadId: string,
		input: NonNullable<AdjustThreadInput["message"]>,
	): Promise<
		| {
				readonly ok: true;
				readonly patch: Partial<NewMessage>;
				readonly after: Record<string, unknown>;
		  }
		| { readonly ok: false; readonly problems: Problem[] }
	> {
		const row = await store.findMessage(ctx.db, { id: input.id });
		if (!row || row.threadId !== threadId)
			return {
				ok: false,
				problems: [{ code: "not_found", message: `Message ${input.id} not found in this thread` }],
			};
		if (isUnavailableMessage(row)) return { ok: false, problems: [MESSAGE_CHANGED_PROBLEM] };
		const patch: Partial<NewMessage> = {};
		const after: Record<string, unknown> = { messageId: row.id };
		if (input.change !== undefined) {
			const payload = JSON.parse(row.payload) as Record<string, unknown>;
			const change = proposedChangeSchema.safeParse(payload.change);
			if (row.type !== "plain" || !change.success)
				return {
					ok: false,
					problems: [
						{ code: "no_change", message: "That message proposes no change.", path: "message" },
					],
				};
			if (change.data.settled)
				return {
					ok: false,
					problems: [
						{
							code: "change_settled",
							message: "This change was already applied or dismissed.",
							path: "message.change",
						},
					],
				};
			const settled = { state: input.change, by: ctx.actor, at: ctx.now };
			patch.payload = JSON.stringify({ ...payload, change: { ...change.data, settled } });
			after.change = settled;
		}
		if (input.resolved !== undefined) {
			if (row.type !== "plain")
				return {
					ok: false,
					problems: [
						{
							code: "message_immutable",
							message: "Only a comment can be resolved or reopened.",
							path: "message.resolved",
						},
					],
				};
			patch.resolvedAt = input.resolved ? ctx.now : null;
			after.resolvedAt = patch.resolvedAt;
		}
		if (input.huddle !== undefined) {
			if (row.type !== "huddle")
				return {
					ok: false,
					problems: [
						{ code: "not_a_huddle", message: "That message is not a huddle.", path: "message" },
					],
				};
			const parsed = huddlePayloadSchema.safeParse(JSON.parse(row.payload));
			if (!parsed.success)
				return {
					ok: false,
					problems: [
						{ code: "huddle_corrupt", message: "Huddle payload unreadable.", path: "message" },
					],
				};
			if (parsed.data.endedAt !== null)
				return {
					ok: false,
					problems: [
						{ code: "huddle_ended", message: "This huddle has already ended.", path: "message" },
					],
				};
			if (input.huddle === "join") {
				const actor = await deps.users.getUserById(ctx.db, ctx.actor);
				if (actor?.kind !== "human")
					return {
						ok: false,
						problems: [
							{
								code: "huddle_not_human",
								message: "Only a human may join a huddle.",
								path: "message",
							},
						],
					};
			}
			const updated =
				input.huddle === "join"
					? applyHuddleJoin(parsed.data, ctx.actor, ctx.now)
					: applyHuddleLeave(parsed.data, ctx.actor, ctx.now);
			patch.payload = JSON.stringify(updated);
			after.huddle = input.huddle;
			after.huddleEndedAt = updated.endedAt;
		}
		return { ok: true, patch, after };
	}

	// -----------------------------------------------------------------------
	// adjust_thread
	// -----------------------------------------------------------------------
	async function adjustThreadRun(
		ctx: ActionContext,
		input: AdjustThreadInput,
	): Promise<{ ok: true; data: ThreadView } | { ok: false; problems: readonly Problem[] }> {
		const pureProblems = adjustThreadInvariants(input);
		if (pureProblems.length > 0) return { ok: false, problems: pureProblems };

		const now = ctx.now;
		if (input.id === undefined) {
			const host = input.host ?? { kind: "user" as HostKind, id: ctx.actor };
			const members = [...new Set([ctx.actor, ...(input.members ?? [])])];
			const threadId = randomUUID();
			const values: NewThread = {
				id: threadId,
				hostKind: host.kind,
				hostId: host.id,
				initiatorId: ctx.actor,
				participants: JSON.stringify(members),
				pinned: input.pinned ?? false,
				position: input.position ?? 0,
				lastActiveAt: now,
				createdAt: now,
			};
			const createdChangeId = randomUUID();
			const createdAfter = {
				id: threadId,
				hostKind: host.kind,
				hostId: host.id,
				initiatorId: ctx.actor,
				members,
				title: input.title ?? null,
				pinned: values.pinned,
				position: values.position,
				createdAt: now,
			};
			const created = await ctx.db.transaction(async (tx) => {
				if (!(await canReadDocumentHost(deps, tx, ctx.actor, host.kind, host.id))) return false;
				await store.insertThread(tx as HyperIdleDb, values);
				await deps.changes.appendChange(tx, {
					id: createdChangeId,
					object: "thread",
					objectId: threadId,
					kind: "created",
					actor: ctx.actor,
					before: null,
					after: JSON.stringify(createdAfter),
					at: now,
				});
				if (input.title !== undefined && input.title !== null) {
					await store.updateThread(tx as HyperIdleDb, threadId, { title: input.title });
				}
				return true;
			});
			if (!created)
				return { ok: false, problems: [{ code: "not_found", message: "Document not found" }] };
			const createdRow: PushableChange = {
				id: createdChangeId,
				objectId: threadId,
				kind: "created",
				actor: ctx.actor,
				before: null,
				after: createdAfter,
				at: now,
			};
			pushChanges(deps, [createdRow]);
			emitObjectEvents(ctx.eventBus, [createdRow]);
			return openThreadRun(ctx, { id: threadId });
		}

		const row = await store.findThread(ctx.db, { id: input.id });
		if (!row)
			return {
				ok: false,
				problems: [{ code: "not_found", message: `Thread ${input.id} not found` }],
			};
		const members = parseParticipants(row.participants);
		const documentReadable = await canReadDocumentHost(
			deps,
			ctx.db,
			ctx.actor,
			row.hostKind,
			row.hostId,
		);
		if (!documentReadable) return { ok: false, problems: [threadNotFound(row.id)] };
		if (
			!canWriteThread(ctx.actor, { hostKind: row.hostKind as HostKind, members, documentReadable })
		) {
			return {
				ok: false,
				problems: [{ code: "not_a_member", message: "You are not a member of this thread." }],
			};
		}
		if (row.deletedAt !== null && input.deleted !== false) {
			return {
				ok: false,
				problems: [{ code: "thread_deleted", message: "This thread was deleted." }],
			};
		}

		const before: Record<string, unknown> = {};
		const after: Record<string, unknown> = {};
		const patch: Partial<NewThread> = {};
		const message = input.message ? await adjustMessage(ctx, input.id, input.message) : undefined;
		if (message && !message.ok) return { ok: false, problems: message.problems };
		if (message?.ok) after.message = message.after;
		if (input.title !== undefined && input.title !== row.title) {
			before.title = row.title;
			after.title = input.title;
			patch.title = input.title;
		}
		if (input.members !== undefined) {
			const newMembers = [...new Set(input.members)];
			const sameSet =
				newMembers.length === members.length && newMembers.every((m) => members.includes(m));
			if (!sameSet) {
				before.members = members;
				after.members = newMembers;
				patch.participants = JSON.stringify(newMembers);
			}
		}
		if (input.resolved !== undefined) {
			const newResolvedAt = input.resolved ? now : null;
			if (newResolvedAt !== row.resolvedAt) {
				before.resolvedAt = row.resolvedAt;
				after.resolvedAt = newResolvedAt;
				patch.resolvedAt = newResolvedAt;
			}
		}
		if (input.pinned !== undefined && input.pinned !== row.pinned) {
			before.pinned = row.pinned;
			after.pinned = input.pinned;
			patch.pinned = input.pinned;
		}
		if (input.position !== undefined && input.position !== row.position) {
			before.position = row.position;
			after.position = input.position;
			patch.position = input.position;
		}
		if (input.deleted !== undefined) {
			const newDeletedAt = input.deleted ? now : null;
			if (newDeletedAt !== row.deletedAt) {
				before.deletedAt = row.deletedAt;
				after.deletedAt = newDeletedAt;
				patch.deletedAt = newDeletedAt;
			}
		}

		if (Object.keys(after).length > 0) {
			const changeId = randomUUID();
			const changeBefore = { id: input.id, ...before };
			let changeAfter: Record<string, unknown> = { id: input.id, ...after };
			try {
				await ctx.db.transaction(async (tx) => {
					if (!(await canReadDocumentHost(deps, tx, ctx.actor, row.hostKind, row.hostId))) {
						throw new AdjustRefused([threadNotFound(row.id)]);
					}
					let messagePatch = message?.ok ? message.patch : undefined;
					// Join and leave rewrite the whole huddle, so read it again under the thread's lock: two
					// people leaving at once must not undo each other.
					if (input.message?.huddle !== undefined) {
						await store.findThreadForUpdate(tx as HyperIdleDb, { id: input.id as string });
						const fresh = await adjustMessage(
							{ ...ctx, db: tx as HyperIdleDb },
							input.id as string,
							input.message,
						);
						if (!fresh.ok) throw new AdjustRefused(fresh.problems);
						messagePatch = fresh.patch;
						changeAfter = { ...changeAfter, message: fresh.after };
					}
					if (Object.keys(patch).length > 0)
						await store.updateThread(tx as HyperIdleDb, input.id as string, patch);
					if (messagePatch && input.message)
						await store.updateMessage(tx as HyperIdleDb, input.message.id, messagePatch);
					await deps.changes.appendChange(tx, {
						id: changeId,
						object: "thread",
						objectId: input.id as string,
						kind: "changed",
						actor: ctx.actor,
						before: JSON.stringify(changeBefore),
						after: JSON.stringify(changeAfter),
						at: now,
					});
				});
			} catch (e) {
				if (e instanceof AdjustRefused) return { ok: false, problems: e.problems };
				throw e;
			}
			const changedRow: PushableChange = {
				id: changeId,
				objectId: input.id as string,
				kind: "changed",
				actor: ctx.actor,
				before: changeBefore,
				after: changeAfter,
				at: now,
			};
			pushChanges(deps, [changedRow]);
			emitObjectEvents(ctx.eventBus, [changedRow]);
		}

		// Not `openThreadRun` — that guard would refuse a `deleted:true` adjust
		// its own successful result (see `assembleThreadView`'s doc comment).
		// `canWriteThread` above already establishes the actor may see this.
		const finalRow = await store.findThread(ctx.db, { id: input.id as string });
		if (!finalRow) {
			return {
				ok: false,
				problems: [{ code: "not_found", message: `Thread ${input.id} not found` }],
			};
		}
		return { ok: true, data: await assembleThreadView(ctx, finalRow) };
	}

	return [
		{ declaration: searchThreadsDeclaration, run: searchThreadsRun } as Action,
		{ declaration: openThreadDeclaration, run: openThreadRun } as Action,
		{ declaration: sendMessageDeclaration, run: sendMessageRun } as Action,
		{ declaration: adjustThreadDeclaration, run: adjustThreadRun } as Action,
	];
}

/**
 * The review a message points into must be one in the same thread: a comment's pin must fit the
 * part it names, and a round must follow a review that is there.
 */
async function reviewLinkProblems(
	ctx: ActionContext,
	input: SendMessageInput,
	threadId: string | undefined,
): Promise<Problem[]> {
	const reviewIn = async (id: string) => {
		const row = await store.findMessage(ctx.db, { id });
		if (row?.type !== "review" || row.threadId !== threadId || isUnavailableMessage(row))
			return undefined;
		const parsed = reviewPayloadSchema.safeParse(parseJson(row.payload));
		return parsed.success ? parsed.data : undefined;
	};
	const anchored = input.anchor?.review;
	if (anchored !== undefined) {
		const review = await reviewIn(anchored);
		if (!review)
			return [
				{
					code: "anchor_review_unknown",
					message: "That review is not in this thread.",
					path: "anchor.review",
				},
			];
		if (input.anchor) return pinProblems(input.anchor, review.parts ?? []);
	}
	const previous = input.review?.previousReviewId;
	if (previous !== undefined && !(await reviewIn(previous)))
		return [
			{
				code: "previous_review_unknown",
				message: "The round this one follows must be a review in this thread.",
				path: "review.previousReviewId",
			},
		];
	return [];
}

/** The one non-null body out of the five `send_message` may carry. */
function messageBodyOf(input: SendMessageInput): {
	type: MessageType;
	payload: Record<string, unknown>;
} {
	if (input.text !== undefined) {
		return {
			type: "plain",
			payload: {
				text: input.text,
				...(input.format === "html" ? { format: "html" } : {}),
				...(input.refs !== undefined ? { refs: input.refs } : {}),
				...(input.anchor !== undefined ? { anchor: input.anchor } : {}),
				...(input.change !== undefined ? { change: input.change } : {}),
			},
		};
	}
	if (input.review !== undefined)
		return { type: "review", payload: input.review as unknown as Record<string, unknown> };
	if (input.questionnaire !== undefined)
		return {
			type: "questionnaire",
			payload: input.questionnaire as unknown as Record<string, unknown>,
		};
	if (input.verdict !== undefined)
		return {
			type: "verdict",
			payload: {
				decision: input.verdict.decision,
				resolvesMessageId: input.verdict.resolvesMessageId,
				...(input.verdict.note !== undefined ? { note: input.verdict.note } : {}),
			},
		};
	if (input.huddle !== undefined) return { type: "huddle", payload: {} };
	return { type: "answer", payload: input.answer as unknown as Record<string, unknown> };
}

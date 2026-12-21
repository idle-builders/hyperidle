import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { ChangeRow, PersonReason, Problem } from "@hyperidle/domain-model";
import { OBJECT_EVENTS } from "@hyperidle/domain-model";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import { PendingWork } from "@hyperidle/event-bus";
import type { ActionContext, SearchDocumentsRunFn } from "./action-types.js";
import { insertFollow, listFollows } from "./follows-store.js";
import { type InboxNudge, tellUser } from "./inbox-tell.js";
import { findUser, type UserWithTeams } from "./user-store.js";

const logger = createLogger({ pkg: "user.follow-fire" });

/** Structural mirror of `@hyperidle/task`'s `TaskListItem`, narrowed to what reach needs. */
interface TaskReachRow {
	readonly id: string;
	readonly teamId: string;
	readonly ownerAgentId: string | null;
	readonly startedBy: string | null;
}

/** `search_tasks({ids})`, structurally — `@hyperidle/user` may not import `@hyperidle/task`. */
export type SearchTasksReachFn = (
	ctx: ActionContext,
	input: { readonly ids: readonly string[] },
) => Promise<
	| { readonly ok: true; readonly data: readonly TaskReachRow[] }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

/** `search_threads({ids})`, structurally — a follower's reach, or a thread's host for a workflow's. */
export type SearchThreadsReachFn = (
	ctx: ActionContext,
	input: { readonly ids: readonly string[] },
) => Promise<
	| {
			readonly ok: true;
			readonly data: readonly {
				readonly id: string;
				readonly members: readonly string[];
				readonly hostKind: string;
				readonly hostId: string;
			}[];
	  }
	| { readonly ok: false; readonly problems: readonly Problem[] }
>;

export interface FollowFireDeps {
	/** Reach for a `task.*` event — called once per follower, as that follower. */
	readonly searchTasks: SearchTasksReachFn;
	/** Reach for a `thread.*` event — called once per follower, as that follower. */
	readonly searchThreads: SearchThreadsReachFn;
	/** Reach for a `document.*` event — same shape, called as the follower. */
	readonly searchDocuments: SearchDocumentsRunFn;
	/** The WS nudge for a new inbox row. Absent → no push (no WS wired). */
	readonly wsPush?: InboxNudge;
}

function actionContextFor(
	db: HyperIdleDb,
	eventBus: EventBus,
	actor: string,
	now: string,
): ActionContext {
	return { actor, db, eventBus, now, internal: true };
}

/** A user's teams, or "every team" for a factory-wide user in none. */
function teamsOf(user: UserWithTeams): ReadonlySet<string> | "all" {
	return user.teamIds.length > 0 ? new Set(user.teamIds) : "all";
}

/**
 * Whether `follower` reaches the changed object — the same rule
 * `search_*` itself applies, never `open_*`.
 */
async function reaches(
	db: HyperIdleDb,
	eventBus: EventBus,
	follower: UserWithTeams,
	change: ChangeRow,
	deps: Pick<FollowFireDeps, "searchTasks" | "searchThreads" | "searchDocuments">,
): Promise<boolean> {
	const now = new Date().toISOString();
	if (change.object === "task") {
		const result = await deps.searchTasks(actionContextFor(db, eventBus, follower.id, now), {
			ids: [change.objectId],
		});
		const row = result.ok ? result.data[0] : undefined;
		if (!row) return false;
		if (row.ownerAgentId === follower.id) return true;
		const teams = teamsOf(follower);
		return teams === "all" || teams.has(row.teamId);
	}
	if (change.object === "thread") {
		const result = await deps.searchThreads(actionContextFor(db, eventBus, follower.id, now), {
			ids: [change.objectId],
		});
		return result.ok && result.data.length > 0;
	}
	if (change.object === "document") {
		const result = await deps.searchDocuments(actionContextFor(db, eventBus, follower.id, now), {
			ids: [change.objectId],
		});
		return result.ok && result.data.length > 0;
	}
	// change.object === "user"
	const row = await findUser(db, { id: change.objectId });
	if (!row) return false;
	if (row.id === follower.id || row.ownerUserId === follower.id) return true;
	if (row.teamIds.length === 0) return false;
	const teams = teamsOf(follower);
	return teams === "all" || row.teamIds.some((teamId) => teams.has(teamId));
}

/** What a change says about one message or one task, read without trusting its shape. */
function field(row: Record<string, unknown> | null, key: string): unknown {
	return row === null ? undefined : row[key];
}

/**
 * The people a change concerns, each with the reason: a review raised for them, a mention
 * of them, or a task they started ending done or stuck.
 */
async function concerned(
	db: HyperIdleDb,
	eventBus: EventBus,
	change: ChangeRow,
	deps: Pick<FollowFireDeps, "searchTasks" | "searchThreads">,
): Promise<Array<readonly [PersonReason, string]>> {
	const ctx = actionContextFor(db, eventBus, change.actor, change.at);
	if (change.object === "thread" && change.kind === "message" && change.before === null) {
		const type = field(change.after, "type");
		const payload = field(change.after, "payload") as Record<string, unknown> | undefined;
		if (type === "review") {
			const reviewer = payload?.reviewer;
			if (typeof reviewer === "string") return [["review.raised_for_me", reviewer]];
			const found = await deps.searchThreads(ctx, { ids: [change.objectId] });
			const members = found.ok ? (found.data[0]?.members ?? []) : [];
			return members.map((id) => ["review.raised_for_me", id] as const);
		}
		if (type === "huddle") {
			const found = await deps.searchThreads(ctx, { ids: [change.objectId] });
			const members = found.ok ? (found.data[0]?.members ?? []) : [];
			// Ring every other human member — same reason as a mention so it surfaces in the inbox.
			return members
				.filter((id) => id !== change.actor)
				.map((id) => ["mention.of_me", id] as const);
		}
		if (type === "plain" && Array.isArray(payload?.refs)) {
			return (payload.refs as Array<{ kind?: unknown; identityId?: unknown }>).flatMap((ref) =>
				ref.kind === "mention" && typeof ref.identityId === "string"
					? [["mention.of_me", ref.identityId] as const]
					: [],
			);
		}
		return [];
	}
	if (change.object === "task" && change.kind === "changed") {
		const state = field(change.after, "state");
		if ((state !== "done" && state !== "blocked") || field(change.before, "state") === state)
			return [];
		const found = await deps.searchTasks(ctx, { ids: [change.objectId] });
		const startedBy = found.ok ? found.data[0]?.startedBy : null;
		return startedBy ? [["started.done_or_stuck", startedBy]] : [];
	}
	return [];
}

/** A person's reasons: each one the change concerns tells them, once. */
async function tellPeople(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: FollowFireDeps,
): Promise<void> {
	const change = event.change;
	for (const [reason, userId] of await concerned(db, eventBus, change, deps)) {
		if (userId === change.actor) continue;
		const [follow] = await listFollows(db, { userId, event: reason, paused: false });
		if (!follow || follow.createdAt >= change.at) continue;
		const person = await findUser(db, { id: userId });
		if (person?.kind !== "human") continue;
		if (!(await reaches(db, eventBus, person, change, deps))) continue;
		await tellUser(
			db,
			{
				userId: person.id,
				reason: "follow",
				key: `change:${change.id}`,
				changeId: change.id,
				followId: follow.id,
				objectId: change.objectId,
			},
			change.at,
			deps.wsPush,
		);
	}
}

async function fireForEvent(
	db: HyperIdleDb,
	eventBus: EventBus,
	event: ObjectChangeEvent,
	deps: FollowFireDeps,
): Promise<void> {
	const change = event.change;
	await tellPeople(db, eventBus, event, deps);
	const eventFollows = await listFollows(db, { event: event.type, paused: false });
	if (eventFollows.length === 0) return;
	const woke = new Set(event.woke ?? []);
	// @lore: follow filter — createdAt < change.at blocks self-wake on agent.created; woke set prevents double notification
	const candidates = eventFollows.filter(
		(f) =>
			f.userId !== change.actor &&
			!woke.has(f.userId) &&
			f.createdAt < change.at &&
			(f.objectId === null || f.objectId === change.objectId),
	);
	for (const follow of candidates) {
		const follower = await findUser(db, { id: follow.userId });
		if (!follower) continue;
		// @lore: follows are person-only; agents have workflows instead
		if (follower.kind !== "human") continue;
		const reached = await reaches(db, eventBus, follower, change, deps);
		if (!reached) continue;
		if (follow.objectId !== null && !(await hearsFollows(db, follower.id))) continue;
		// Key is per-change (not per-follow) to prevent double notification when
		// the same person has both a broad and an object-specific follow for one change.
		await tellUser(
			db,
			{
				userId: follower.id,
				reason: "follow",
				key: `change:${change.id}`,
				changeId: change.id,
				followId: follow.id,
				objectId: change.objectId,
			},
			change.at,
			deps.wsPush,
		);
	}
}

/** A person hears what they follow only while "Something I follow changes" is on. */
async function hearsFollows(db: HyperIdleDb, userId: string): Promise<boolean> {
	const on = await listFollows(db, { userId, event: "followed.changed", paused: false });
	return on.length > 0;
}

/** A person follows the task they start, so what happens to it reaches them. */
async function followWhatTheyStart(db: HyperIdleDb, event: ObjectChangeEvent): Promise<void> {
	const change = event.change;
	const starter = await findUser(db, { id: change.actor });
	if (starter?.kind !== "human") return;
	await insertFollow(db, {
		id: crypto.randomUUID(),
		userId: starter.id,
		event: "task.changed",
		objectId: change.objectId,
		paused: false,
		createdAt: change.at,
		updatedAt: change.at,
	});
}

/** Unsubscribe every registered listener — the app's own disposer shape. */
export type FollowFireDisposer = () => Promise<void>;

/**
 * Register the follow-fire mechanism on the nine object events.
 * Mirrors `app.ts`'s own dependency-watcher registration.
 */
export function registerFollowFire(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: FollowFireDeps,
): FollowFireDisposer {
	const pending = new PendingWork();
	const unsubscribers = OBJECT_EVENTS.map((eventType) =>
		eventBus.on(eventType, (event) => {
			pending.track(
				fireForEvent(db, eventBus, event, deps).catch((error) => {
					logger.error("follow fire failed", {
						eventType,
						changeId: event.change.id,
						error: error instanceof Error ? error.message : String(error),
					});
				}),
			);
		}),
	);
	unsubscribers.push(
		eventBus.on("task.created", (event) => {
			pending.track(
				followWhatTheyStart(db, event).catch((error) => {
					logger.error("follow on start failed", {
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

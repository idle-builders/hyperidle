/**
 * The `sessions` table's accessors. This Service owns the table, so every read
 * and write from outside the package comes through here.
 *
 * These are deliberately not a repository: each one is a specific question the
 * layer above already asked.
 */

import * as fs from "node:fs";
import * as path from "node:path";
import type { SessionOutcome } from "@hyperidle/domain-model";
import type { EventBus, SessionEndedEvent } from "@hyperidle/event-bus";
import { type RunnerDb, type Session, sessions } from "@hyperidle/runner-db";
import { and, desc, eq, inArray, isNotNull, like } from "drizzle-orm";

/** Full row by id; `undefined` on a miss. */
export async function findSessionById(
	db: RunnerDb,
	sessionId: string,
): Promise<Session | undefined> {
	const [row] = await db.select().from(sessions).where(eq(sessions.id, sessionId)).limit(1);
	return row;
}

/**
 * `search_sessions`'s own filter: `ids`/`taskId`/`agentIds`/`state`,
 * newest first, `limit` always resolved by the caller (the
 * action's own default-100 lives in `session-actions.ts`, not here — this
 * accessor never guesses a default).

 */
export interface SessionSearchFilter {
	readonly ids?: readonly string[];
	readonly taskId?: string;
	readonly agentIds?: readonly string[];
	readonly state?: string;
	readonly limit: number;
	readonly offset?: number;
}

/** Full rows, filtered by whichever fields the caller supplies. Newest first. */
export async function listSessions(db: RunnerDb, filter: SessionSearchFilter): Promise<Session[]> {
	const conditions = [];
	if (filter.ids && filter.ids.length > 0) conditions.push(inArray(sessions.id, [...filter.ids]));
	if (filter.taskId) conditions.push(eq(sessions.taskId, filter.taskId));
	if (filter.agentIds && filter.agentIds.length > 0) {
		conditions.push(inArray(sessions.agentId, [...filter.agentIds]));
	}
	if (filter.state) conditions.push(eq(sessions.state, filter.state));

	const query = db
		.select()
		.from(sessions)
		.where(conditions.length > 0 ? and(...conditions) : undefined)
		.orderBy(desc(sessions.startedAt))
		.limit(filter.limit);

	return filter.offset ? await query.offset(filter.offset) : await query;
}

/** Input for the no-live-runtime terminal transition. */
export interface EndSessionByCasInput {
	readonly sessionId: string;
	/** From the caller's pre-read row. `sessions.agent_id` is NOT NULL — a run always has an agent; only taskId is optional. */
	readonly agentId: string;
	/** From the caller's pre-read row — the event payload, not a write. */
	readonly taskId: string | null;
	readonly state: "done" | "crashed";
	/** Caller override for the PERSISTED outcome only; the event stays derived. */
	readonly outcome?: string;
	readonly notes?: string;
	readonly now: string;
}

/**
 * End a session that has no live runtime: compare-and-set `active` → terminal,
 * emit `session_ended` if and only if that moved a row, and return the row as
 * it now stands.
 *
 * There is no `where` parameter and no other write door onto `sessions` outside
 * this package, so the `active` predicate cannot be bypassed; the emit sits
 * inside the same function as the CAS, gated on the same rowcount, so it cannot
 * fire for a session someone else already ended.
 *
 * @lore: endSessionByCas — persisted outcome ≠ emitted outcome; row takes input.outcome when supplied; event always derives from state; collapsing them is wrong
 */
export async function endSessionByCas(
	db: RunnerDb,
	eventBus: EventBus,
	input: EndSessionByCasInput,
): Promise<Session | undefined> {
	const { sessionId, state, now } = input;
	const outcome: SessionOutcome = state === "crashed" ? "crashed" : "completed";

	const stateUpdates: Record<string, unknown> = {
		state,
		outcome: input.outcome ?? outcome,
		notes: input.notes,
		endedAt: now,
	};
	const transitioned = await db
		.update(sessions)
		.set(stateUpdates)
		.where(and(eq(sessions.id, sessionId), eq(sessions.state, "active")))
		.returning({ id: sessions.id });

	if (transitioned.length > 0) {
		eventBus.emit<"session_ended">({
			type: "session_ended",
			streamId: sessionId,
			sessionId,
			agentId: input.agentId,
			taskId: input.taskId,
			timestamp: Date.now(),
			outcome,
		} satisfies SessionEndedEvent);
	}

	return await findSessionById(db, sessionId);
}

/** A session that can be continued in a thread. */
export interface ResumableSessionInfo {
	readonly id: string;
	readonly harnessSessionId: string;
	readonly sandboxPath: string;
	readonly taskId: string | null;
	readonly agentId: string;
	/** The sourceKind the original session ran with — preserved on resume so the agent stays in its original context (task vs thread). */
	readonly sourceKind: string | null;
}

/**
 * Find the latest 'done' session this agent ran in a given thread.
 * Matches any session whose sourceCorrelationJson contains the threadId — both
 * assistant-turn sessions and task-run sessions (task runs store threadId in their
 * sourceCorrelation when the task has a thread).
 * Returns undefined when no resumable session exists.
 */
export async function findResumableSessionForThread(
	db: RunnerDb,
	agentId: string,
	threadId: string,
): Promise<ResumableSessionInfo | undefined> {
	const rows = await db
		.select({
			id: sessions.id,
			harnessSessionId: sessions.harnessSessionId,
			sandboxPath: sessions.sandboxSnapshot,
			taskId: sessions.taskId,
			agentId: sessions.agentId,
			sourceKind: sessions.sourceKind,
		})
		.from(sessions)
		.where(
			and(
				eq(sessions.agentId, agentId),
				eq(sessions.state, "done"),
				isNotNull(sessions.harnessSessionId),
				isNotNull(sessions.sandboxSnapshot),
				like(sessions.sourceCorrelationJson, `%"threadId":"${threadId}"%`),
			),
		)
		.orderBy(desc(sessions.startedAt))
		.limit(1);

	const row = rows[0];
	if (!(row?.harnessSessionId && row.sandboxPath)) return undefined;
	return {
		id: row.id,
		harnessSessionId: row.harnessSessionId,
		sandboxPath: row.sandboxPath,
		taskId: row.taskId,
		agentId: row.agentId,
		sourceKind: row.sourceKind,
	};
}

/** Set `notes` and nothing else. */
export async function writeSessionNotes(
	db: RunnerDb,
	sessionId: string,
	notes: string,
): Promise<void> {
	await db.update(sessions).set({ notes }).where(eq(sessions.id, sessionId));
}

export async function saveSessionNotesFile(
	db: RunnerDb,
	sessionId: string,
	sandboxPath: string,
): Promise<void> {
	for (const relPath of ["work/session-notes.md", "work/task-notes.md"]) {
		const fullPath = path.join(sandboxPath, relPath);
		if (!fs.existsSync(fullPath)) continue;
		try {
			const body = fs.readFileSync(fullPath, "utf-8");
			if (body.trim().length > 0) await writeSessionNotes(db, sessionId, body);
		} catch {
			// The async writeback also saves notes.
		}
		return;
	}
}

export async function stopSessionRun(
	db: RunnerDb,
	eventBus: EventBus,
	sessionId: string,
	abort: (sessionId: string) => Promise<boolean>,
): Promise<"aborted" | "marked" | "already_ended"> {
	const row = await findSessionById(db, sessionId);
	if (row?.state !== "active") return "already_ended";

	const wasAborted = await abort(sessionId);
	if (wasAborted) return "aborted";

	const now = new Date().toISOString();
	const updated = await db
		.update(sessions)
		.set({ state: "stopped", outcome: "stopped", endedAt: now })
		.where(and(eq(sessions.id, sessionId), eq(sessions.state, "active")))
		.returning({ id: sessions.id });
	if (updated.length === 0) return "already_ended";

	eventBus.emit<"session_ended">({
		type: "session_ended",
		streamId: sessionId,
		sessionId,
		agentId: row.agentId,
		taskId: row.taskId,
		timestamp: Date.now(),
		outcome: "stopped",
	} satisfies SessionEndedEvent);

	return "marked";
}

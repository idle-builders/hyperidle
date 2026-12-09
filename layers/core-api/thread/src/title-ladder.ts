/**
 * Batched thread title resolver — one query per host-kind bucket, never N+1.
 *
 * Ladder, first match wins:
 *   0. stored `threads.title`
 *   1. assistant thread (two-party `hostKind:"agent"`, by `users.ownerUserId`) → "Assistant"
 *   2. DM (2-participant, user/agent host) → other participant's name
 *   3. host-scoped (`document`) → entity title
 *   4. a team thread a task was made with → the task's title
 *   5. group/feed → deterministic participant-name join, ended runs left out
 *   6. last resort → "Untitled conversation"
 *
 * Never returns a bare uuid or undefined for any row.
 */

import type { Thread as DbThread, HyperIdleDb } from "@hyperidle/db";
import { threadParticipantsSchema } from "@hyperidle/domain-model";

/**
 * A participant's identity as seen by the ladder. Ownership (`ownerUserId`,
 * the `users.ownerUserId` column) is what rung 1/2's "is this my own
 * assistant agent" check reads — every `listUserNames` implementation must
 * carry it, not just a bare name.
 */
export interface ParticipantIdentity {
	readonly name: string;
	readonly ownerUserId?: string | null;
	/** A run that ended: still a participant, but no longer one worth naming. */
	readonly retired?: boolean;
}

export interface TitleLadderDeps {
	readonly listUserNames: (
		db: HyperIdleDb,
		ids: readonly string[],
	) => Promise<ReadonlyMap<string, ParticipantIdentity>>;
	/**
	 * Batched — bound to ONE `search_documents({ids})` call however many
	 * document-hosted rows are in the list, never a per-id loop.
	 * A missing/invisible document has no entry in
	 * the returned map; rung 3 below already falls back to "Deleted document"
	 * when `.get()` misses.
	 */
	readonly getDocumentTitles: (
		db: HyperIdleDb,
		ids: readonly string[],
	) => Promise<ReadonlyMap<string, string>>;
	/** Batched: the title of the top task each of these threads was made with, by thread id. */
	readonly getTaskTitles: (
		db: HyperIdleDb,
		threadIds: readonly string[],
	) => Promise<ReadonlyMap<string, string>>;
}

function identityName(entry: ParticipantIdentity | undefined): string | undefined {
	return entry?.name;
}

function identityOwnerUserId(entry: ParticipantIdentity | undefined): string | null | undefined {
	return entry?.ownerUserId;
}

function parseParticipants(raw: string): string[] {
	try {
		return threadParticipantsSchema.parse(JSON.parse(raw));
	} catch {
		return [];
	}
}

export async function resolveThreadTitles(
	db: HyperIdleDb,
	rows: readonly DbThread[],
	requestingUserId: string,
	deps: TitleLadderDeps,
): Promise<Map<string, string>> {
	const titleMap = new Map<string, string>();
	if (rows.length === 0) return titleMap;

	const kiIds: string[] = [];
	const teamThreadIds: string[] = [];
	const allParticipantIds = new Set<string>();
	for (const row of rows) {
		for (const p of parseParticipants(row.participants)) allParticipantIds.add(p);
		if (row.hostKind === "document") kiIds.push(row.hostId);
		if (row.hostKind === "team" && !row.title?.trim()) teamThreadIds.push(row.id);
	}

	const [kiMap, taskTitleMap, userNameMap] = await Promise.all([
		kiIds.length > 0
			? deps.getDocumentTitles(db, kiIds)
			: Promise.resolve(new Map<string, string>()),
		teamThreadIds.length > 0
			? deps.getTaskTitles(db, teamThreadIds)
			: Promise.resolve(new Map<string, string>()),
		allParticipantIds.size > 0
			? deps.listUserNames(db, [...allParticipantIds])
			: Promise.resolve(new Map<string, ParticipantIdentity>()),
	]);

	for (const row of rows) {
		// Rung 0: the stored title wins over everything computed.
		if (row.title !== null && row.title.trim().length > 0) {
			titleMap.set(row.id, row.title);
			continue;
		}

		const parts = parseParticipants(row.participants);

		// Rung 1: assistant thread — ownership (`users.ownerUserId`), never
		// id shape, decides. `hostKind:"agent"`, two-party direct thread: what
		// `send_message`'s single-agent-recipient branch creates
		// (thread-actions.ts) — the thread is hosted by the AGENT party, not
		// the human.
		if (
			row.hostKind === "agent" &&
			parts.length === 2 &&
			identityOwnerUserId(userNameMap.get(row.hostId)) === requestingUserId
		) {
			titleMap.set(row.id, "Assistant");
			continue;
		}

		// Rung 2: DM (2 participants, user or agent host).
		if ((row.hostKind === "user" || row.hostKind === "agent") && parts.length === 2) {
			const otherId = parts.find((p) => p !== requestingUserId);
			if (otherId !== undefined) {
				const entry = userNameMap.get(otherId);
				const name = identityName(entry);
				if (name) {
					titleMap.set(row.id, name);
					continue;
				}
				titleMap.set(
					row.id,
					identityOwnerUserId(entry) === requestingUserId ? "Assistant" : "Unknown participant",
				);
				continue;
			}
		}

		// Rung 3: host-scoped (document) — task threads are team-hosted.
		if (row.hostKind === "document") {
			const title = kiMap.get(row.hostId);
			titleMap.set(row.id, title ?? "Deleted document");
			continue;
		}

		// Rung 4: a task's own thread is named by the task.
		const taskTitle = row.hostKind === "team" ? taskTitleMap.get(row.id) : undefined;
		if (taskTitle) {
			titleMap.set(row.id, taskTitle);
			continue;
		}

		// Rung 5: group/feed — deterministic participant-name join.
		const resolvedNames = parts
			.filter((p) => !userNameMap.get(p)?.retired)
			.map((p) => identityName(userNameMap.get(p)))
			.filter((n): n is string => n !== undefined)
			.sort();
		if (resolvedNames.length > 0) {
			const first2 = resolvedNames.slice(0, 2).join(", ");
			const extra = resolvedNames.length > 2 ? ` +${resolvedNames.length - 2}` : "";
			titleMap.set(row.id, `${first2}${extra}`);
			continue;
		}

		// Rung 6: last resort.
		titleMap.set(row.id, "Untitled conversation");
	}

	return titleMap;
}

import type { HyperIdleDb } from "@hyperidle/db";
import {
	type InlineRef,
	type MentionRef,
	RUN_PROGRAMS,
	type RunProgram,
	resolveMentionsInText,
} from "@hyperidle/domain-model";

interface ProgramMention {
	readonly ref: MentionRef;
	readonly program: RunProgram;
	readonly discipline?: string;
}

export interface MentionResolverDeps {
	/** Every user in the organisation — there is one, so anyone may be mentioned. */
	readonly listEveryone: (db: HyperIdleDb) => Promise<
		ReadonlyArray<{
			readonly id: string;
			readonly name: string;
			readonly role: string;
			readonly run?: boolean;
		}>
	>;
}

/**
 * Case-insensitive name→identity map for mention resolution. The pool is
 * everyone in the organisation except the hidden system actor. A name
 * collision keeps the deterministic rule — sorted by id, first wins — except
 * a current participant always wins over a non-participant sharing the name.
 */
async function buildMentionLookup(
	db: HyperIdleDb,
	participantIds: readonly string[],
	deps: MentionResolverDeps,
): Promise<Map<string, { identityId: string; displayName: string }>> {
	const pool = (await deps.listEveryone(db)).filter((r) => r.role !== "system");
	const participantIdSet = new Set(participantIds);
	const byId = (a: { id: string }, b: { id: string }) => a.id.localeCompare(b.id);
	const orderedPool = [
		...pool.filter((r) => participantIdSet.has(r.id)).sort(byId),
		...pool.filter((r) => !participantIdSet.has(r.id)).sort(byId),
	];

	const map = new Map<string, { identityId: string; displayName: string }>();
	for (const row of orderedPool) {
		// Everyone is @-mentionable by id — the one handle that never collides, and the one
		// agents see beside each author in a conversation.
		const idKey = row.id.toLowerCase();
		if (!map.has(idKey)) map.set(idKey, { identityId: row.id, displayName: row.name });
	}
	for (const row of orderedPool) {
		// Runs are excluded from the name pool (names like "Claude for X" collide across runs).
		if (!row.run) {
			const key = row.name.toLowerCase();
			if (!map.has(key)) map.set(key, { identityId: row.id, displayName: row.name });
		}
	}
	return map;
}

/**
 * Resolve @mention candidates from a plain message's text. Returns the
 * enriched refs array, the set of newly-mentioned participant ids
 * (excluding the sender and anyone already a member), and `mentionedIds` —
 * every resolved mention id excluding the sender, whether or not already a member.
 * @lore: a mention of an agent already in the thread must still wake it — `agentsToWake` reads `mentionedIds`, not `newParticipantIds`
 */
export async function resolveMentionsForMessage(
	db: HyperIdleDb,
	text: string,
	existingRefs: readonly InlineRef[],
	participantIds: readonly string[],
	senderId: string,
	deps: MentionResolverDeps,
	useExplicitMentions = false,
): Promise<{
	refs: InlineRef[];
	programMentions: ProgramMention[];
	newParticipantIds: string[];
	mentionedIds: string[];
}> {
	if (useExplicitMentions) {
		const mentionedIds = existingRefs.flatMap((ref) =>
			ref.kind === "mention" && ref.identityId !== senderId ? [ref.identityId] : [],
		);
		return {
			refs: [...existingRefs],
			programMentions: [],
			newParticipantIds: mentionedIds.filter((id) => !participantIds.includes(id)),
			mentionedIds,
		};
	}
	if (!text.includes("@")) {
		return {
			refs: [...existingRefs],
			programMentions: [],
			newParticipantIds: [],
			mentionedIds: [],
		};
	}

	const nameMap = await buildMentionLookup(db, participantIds, deps);
	const programsById = new Map<string, RunProgram>();
	for (const program of Object.keys(RUN_PROGRAMS) as RunProgram[]) {
		if (nameMap.has(program)) continue;
		const identityId = `program:${program}`;
		const displayName = program.charAt(0).toUpperCase() + program.slice(1);
		programsById.set(identityId, program);
		nameMap.set(program, { identityId, displayName });
	}
	for (const match of text.matchAll(/(?:^|\s)@([a-z]+)\/([\p{L}\p{N}_-]+)/giu)) {
		const program = match[1]?.toLowerCase() ?? "";
		const discipline = match[2]?.toLowerCase() ?? "";
		const entry = nameMap.get(program);
		const key = `${program}/${discipline}`;
		if (entry && programsById.has(entry.identityId) && !nameMap.has(key)) {
			nameMap.set(key, entry);
		}
	}

	const participantSet = new Set(participantIds);
	const refs = [...existingRefs];
	const programMentions: ProgramMention[] = [];
	const mentionedIds: string[] = [];
	for (const mention of resolveMentionsInText(text, nameMap)) {
		const ref: MentionRef = { kind: "mention", ...mention };
		const program = programsById.get(mention.identityId);
		if (program) {
			const discipline = mention.sourceText.split("/")[1]?.toLowerCase();
			programMentions.push({ ref, program, ...(discipline ? { discipline } : {}) });
		} else if (mention.identityId !== senderId) {
			mentionedIds.push(mention.identityId);
		}
		refs.push(ref);
	}
	const newParticipantIds = mentionedIds.filter((id) => !participantSet.has(id));
	return { refs, programMentions, newParticipantIds, mentionedIds };
}

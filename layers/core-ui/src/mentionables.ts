import {
	RUN_PROGRAMS,
	type RunProgram,
	resolveMentionsInText,
	type UserRow,
} from "@hyperidle/domain-model";
import { initials, programMark, programName } from "./sidebar-lists";

/** Someone you can @mention: agents and people are the same kind of thing, in one list. */
export interface Mentionable {
	readonly id: string;
	readonly name: string;
	readonly initials: string;
	readonly human: boolean;
	/** What they do: whose agent, or a person, and their craft. */
	readonly what: string;
	/** How busy they are: an agent's running sessions; a person only says when away. */
	readonly load: string;
	/** Set for `@claude` and the like: an agent program, not a member; mentioning it starts a run. */
	readonly program?: RunProgram;
}

export function mentionables(
	users: readonly UserRow[],
	you: string,
	includePrograms = false,
): Mentionable[] {
	const byId = new Map(users.map((u) => [u.id, u]));
	const members = users
		.filter((u) => u.id !== you && u.role !== "system" && u.status !== "retired")
		.map((u) => {
			const human = u.kind === "human";
			const owner = u.ownerUserId ? byId.get(u.ownerUserId) : undefined;
			const whose = human
				? "Person"
				: u.ownerUserId === you
					? "Your agent"
					: owner
						? `${owner.name.split(" ")[0]}'s agent`
						: "Agent";
			return {
				id: u.id,
				name: u.name,
				initials: initials(u.name),
				human,
				what: u.discipline ? `${whose} · ${u.discipline}` : whose,
				load: human ? (u.status === "active" ? "" : "away") : "idle",
			};
		});
	return includePrograms ? [...members, ...programMentionables(users)] : members;
}

/**
 * The agent programs, for the chat box: `@claude` starts a fresh run of Claude there. A named
 * agent with the same name wins the mention, so its program is left out.
 */
function programMentionables(users: readonly UserRow[]): Mentionable[] {
	const taken = new Set(
		users.filter((u) => u.role !== "system" && !u.run).map((u) => u.name.toLowerCase()),
	);
	return (Object.keys(RUN_PROGRAMS) as RunProgram[])
		.filter((program) => !taken.has(program))
		.map((program) => ({
			id: `program:${program}`,
			name: program,
			initials: programMark(program),
			human: false,
			what: `Starts a new ${programName(program)} run`,
			load: "",
			program,
		}));
}

export type Mentioned = Mentionable & { readonly sourceText: string };

export function mentionedIn(text: string, options: readonly Mentionable[]): Mentioned[] {
	const byId = new Map(options.map((m) => [m.id, m]));
	const names = new Map<string, { identityId: string; displayName: string }>();
	for (const m of [...options].sort((a, b) => a.id.localeCompare(b.id))) {
		const key = m.name.toLowerCase();
		if (!names.has(key)) names.set(key, { identityId: m.id, displayName: m.name });
	}
	for (const match of text.matchAll(/(?:^|\s)@([a-z]+)\/([\p{L}\p{N}_-]+)/giu)) {
		const program = match[1]?.toLowerCase() ?? "";
		const key = `${program}/${match[2]?.toLowerCase()}`;
		const entry = names.get(program);
		if (entry && byId.get(entry.identityId)?.program && !names.has(key)) names.set(key, entry);
	}
	return resolveMentionsInText(text, names).flatMap(({ identityId, sourceText }) => {
		const option = byId.get(identityId);
		return option ? [{ ...option, sourceText }] : [];
	});
}

/** Exact matches lead, then prefixes, then names containing the query. */
export function matching(all: readonly Mentionable[], query: string): Mentionable[] {
	const q = query.toLowerCase();
	const exact = all.filter((m) => m.name.toLowerCase() === q);
	const starts = all.filter((m) => {
		const name = m.name.toLowerCase();
		return name !== q && name.startsWith(q);
	});
	const contains = all.filter(
		(m) => !m.name.toLowerCase().startsWith(q) && m.name.toLowerCase().includes(q),
	);
	return [...exact, ...starts, ...contains];
}

/** The `@query` being typed right before the caret, if any. */
export function typedMention(text: string, caret: number): { at: number; query: string } | null {
	const before = text.slice(0, caret);
	const m = /(?:^|\s)@([^@\n]{0,40})$/.exec(before);
	if (!m || m[1] === undefined) return null;
	if (/\s\s/.test(m[1]) || m[1].startsWith(" ")) return null;
	return { at: caret - m[1].length - 1, query: m[1] };
}

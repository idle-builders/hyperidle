import {
	isRedactedPayload,
	type Message,
	SYSTEM_ACTOR_ID,
	SYSTEM_ACTOR_NAME,
} from "@hyperidle/domain-model";

interface PersonDetails {
	readonly name: string;
	readonly run?: boolean;
	readonly hasKey?: boolean;
	readonly runnerConnected?: boolean;
	readonly status?: string;
	readonly program?: string | null;
	readonly discipline?: string | null;
}
type Person = PersonDetails & { readonly human: boolean };
export type People = ReadonlyMap<string, Person>;

/** Everyone who can be in a thread, by id. */
export function peopleOf(
	users: readonly (PersonDetails & { readonly id: string; readonly kind: string })[],
): People {
	return new Map([
		[SYSTEM_ACTOR_ID, { name: SYSTEM_ACTOR_NAME, human: false }],
		...users.map((u): [string, Person] => [
			u.id,
			{
				name: u.name,
				human: u.kind === "human",
				run: u.run,
				hasKey: u.hasKey,
				runnerConnected: u.runnerConnected,
				status: u.status,
				program: u.program,
				discipline: u.discipline,
			},
		]),
	]);
}

/** open_thread returns newest first. Later answers replace earlier ones in display order. */
export function readThreadMessages(raw: readonly Message[] | undefined): {
	readonly messages: readonly Message[];
	readonly resolving: ReadonlyMap<string, Message>;
} {
	const messages = (raw ?? []).filter((m) => m.deletedAt === null).reverse();
	const resolving = new Map<string, Message>();
	for (const m of messages) {
		if (m.type !== "answer" && m.type !== "verdict") continue;
		if (m.redactedAt !== null || isRedactedPayload(m.payload)) continue;
		resolving.set((m.payload as { resolvesMessageId: string }).resolvesMessageId, m);
	}
	return { messages, resolving };
}

/**
 * First agent mentioned in the latest human message, if it ends the visible conversation.
 *
 * @lore: @claude refs carry the run-row UUID, not "program:claude" — thread-actions.ts replaces identityId on send; check runnerConnected on the People entry.
 */
export function pendingAgentMention(
	messages: readonly Message[],
	people: People,
): { displayName: string; why: string } | null {
	const newest = messages[messages.length - 1];
	if (!newest) return null;
	if (newest.type !== "plain") return null;
	if (newest.senderId === SYSTEM_ACTOR_ID) return null;
	const sender = people.get(newest.senderId);
	if (!sender?.human) return null; // only show when a human sent the last message
	const p = newest.payload as {
		refs?: Array<{ kind: string; identityId: string; displayName: string }>;
	};
	const refs = p.refs ?? [];
	for (const r of refs) {
		if (r.kind !== "mention") continue;
		const mentioned = people.get(r.identityId);
		if (!mentioned || mentioned.human) continue;
		const why =
			mentioned.run && mentioned.runnerConnected === false
				? "No runner is connected. Open the HyperIdle app to let it reply."
				: "";
		return { displayName: r.displayName, why };
	}
	return null;
}

export function threadWaitingText(
	messages: readonly Message[],
	people: People,
	queuedAgentName?: string,
): string | null {
	const pending = pendingAgentMention(messages, people);
	if (pending?.why) return `Waiting for ${pending.displayName} to respond — ${pending.why}`;
	if (queuedAgentName) return `${queuedAgentName} is waiting to work on this`;
	return pending ? `Waiting for ${pending.displayName} to respond` : null;
}

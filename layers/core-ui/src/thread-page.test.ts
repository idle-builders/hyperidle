import { type Message, SYSTEM_ACTOR_ID, SYSTEM_ACTOR_NAME } from "@hyperidle/domain-model";
import { expect, test } from "vitest";
import { peopleOf, readThreadMessages } from "./thread-page";

const now = "2026-10-20T10:00:00.000Z";
const reply = (id: string, type: "answer" | "verdict"): Message => ({
	id,
	type,
	threadId: "t",
	senderId: "me",
	payload: { resolvesMessageId: "ask" },
	clientKey: id,
	resolvedAt: null,
	deletedAt: null,
	redactedAt: null,
	createdAt: now,
});

test.each(["answer", "verdict"] as const)("%s uses the last visible resolution", (type) => {
	const old = reply("old", type);
	const latest = reply("latest", type);
	const hidden = { ...reply("hidden", type), redactedAt: now };
	const removed = { ...reply("removed", type), payload: { redacted: true } };
	const deleted = { ...reply("deleted", type), deletedAt: now };
	const raw = Object.freeze([deleted, removed, hidden, latest, old]);
	const { messages, resolving } = readThreadMessages(raw);
	expect(messages).toEqual([old, latest, hidden, removed]);
	expect([...resolving]).toEqual([["ask", latest]]);
});

test("the system actor is present even before users load", () => {
	expect(peopleOf([]).get(SYSTEM_ACTOR_ID)).toEqual({ name: SYSTEM_ACTOR_NAME, human: false });
});

test("an unloaded thread has no visible messages or resolutions", () => {
	expect(readThreadMessages(undefined)).toEqual({ messages: [], resolving: new Map() });
});

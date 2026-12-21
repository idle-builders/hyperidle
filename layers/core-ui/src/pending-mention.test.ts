/** pendingAgentMention: shows "waiting" banner when an agent is mentioned but no session is active. */
import type { Message } from "@hyperidle/domain-model";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import { type People, pendingAgentMention, threadWaitingText } from "./thread-page";

const at = "2026-10-20T10:00:00.000Z";

const msg = (id: string, senderId: string, type: Message["type"], payload: unknown): Message => ({
	id,
	threadId: "t",
	senderId,
	type,
	payload,
	clientKey: `ck-${id}`,
	resolvedAt: null,
	deletedAt: null,
	redactedAt: null,
	createdAt: at,
});

const people = (
	entries: Array<{
		id: string;
		name: string;
		human?: boolean;
		run?: boolean;
		runnerConnected?: boolean;
		program?: string | null;
	}>,
): People =>
	new Map(
		entries.map((e) => [
			e.id,
			{
				name: e.name,
				human: e.human ?? !e.run,
				run: e.run,
				runnerConnected: e.runnerConnected,
				program: e.program,
			},
		]),
	);

/**
 * Real @claude path: thread-actions.ts creates a run-row ("Claude for Pat", UUID "run-uuid-1")
 * and replaces the ref's identityId with that UUID. So refs never carry "program:claude".
 *
 * Thread.tsx passes messages in ASCENDING order (oldest first) — open_thread returns newest-first
 * and Thread.tsx reverses. The @claude mention is the NEWEST message, so it must be LAST in the
 * array. Tests use [olderMsg, @claudeMsg] to match the real shape.
 */
describe("pendingAgentMention — real program mention shape", () => {
	const olderMsg = msg("m0", "human-2", "plain", { text: "earlier message", refs: [] });

	test("shows why when run-row agent exists but runner not connected", () => {
		// Real shape: older message first, @claude mention newest (last)
		const msgs: readonly Message[] = [
			olderMsg,
			msg("m1", "human-1", "plain", {
				text: "@claude hi",
				refs: [
					{
						kind: "mention",
						identityId: "run-uuid-1",
						displayName: "claude",
						sourceText: "@claude",
					},
				],
			}),
		];
		// Run-row exists (created when message was sent) but runner has no live WS connection
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "human-2", name: "Bob", human: true },
			{
				id: "run-uuid-1",
				name: "Claude for Alice",
				run: true,
				runnerConnected: false,
				program: "claude",
			},
		]);
		expect(pendingAgentMention(msgs, p)).toEqual({
			displayName: "claude",
			why: "No runner is connected. Open the HyperIdle app to let it reply.",
		});
		expect(threadWaitingText(msgs, p, "Claude for Alice")).toBe(
			"Waiting for claude to respond — No runner is connected. Open the HyperIdle app to let it reply.",
		);
	});

	test("shows no why when run-row agent has connected runner", () => {
		// Real shape: older message first, @claude mention newest (last)
		const msgs: readonly Message[] = [
			olderMsg,
			msg("m1", "human-1", "plain", {
				text: "@claude hi",
				refs: [
					{
						kind: "mention",
						identityId: "run-uuid-1",
						displayName: "claude",
						sourceText: "@claude",
					},
				],
			}),
		];
		// Runner is live-connected as this run-row agent
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "human-2", name: "Bob", human: true },
			{
				id: "run-uuid-1",
				name: "Claude for Alice",
				run: true,
				runnerConnected: true,
				program: "claude",
			},
		]);
		expect(pendingAgentMention(msgs, p)).toEqual({ displayName: "claude", why: "" });
		expect(threadWaitingText(msgs, p, "Claude for Alice")).toBe(
			"Claude for Alice is waiting to work on this",
		);
	});

	test("shows waiting for named agent (non-run-row) with no why", () => {
		// Real shape: older message first, @agent mention newest (last)
		const msgs: readonly Message[] = [
			olderMsg,
			msg("m1", "human-1", "plain", {
				text: "@aria look at this",
				refs: [
					{
						kind: "mention",
						identityId: "agent-aria",
						displayName: "Aria",
						sourceText: "@aria",
					},
				],
			}),
		];
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "human-2", name: "Bob", human: true },
			{ id: "agent-aria", name: "Aria", run: false, human: false },
		]);
		expect(pendingAgentMention(msgs, p)).toEqual({ displayName: "Aria", why: "" });
	});
});

describe("pendingAgentMention — null cases", () => {
	test("returns null when no messages", () => {
		expect(pendingAgentMention([], new Map())).toBeNull();
	});

	test("returns null when newest message is from an agent", () => {
		const msgs: readonly Message[] = [
			msg("m1", "run-uuid-1", "plain", {
				text: "I will help",
				refs: [],
			}),
		];
		const p = people([
			{ id: "run-uuid-1", name: "Claude for Alice", run: true },
			{ id: "human-1", name: "Alice", human: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message is from the system", () => {
		const msgs: readonly Message[] = [
			msg("m1", SYSTEM_ACTOR_ID, "plain", { text: "notice", refs: [] }),
		];
		const p = people([{ id: "human-1", name: "Alice", human: true }]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message mentions only humans", () => {
		const msgs: readonly Message[] = [
			msg("m1", "human-1", "plain", {
				text: "@bob look at this",
				refs: [
					{
						kind: "mention",
						identityId: "human-2",
						displayName: "Bob",
						sourceText: "@bob",
					},
				],
			}),
		];
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "human-2", name: "Bob", human: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message has no refs", () => {
		const msgs: readonly Message[] = [msg("m1", "human-1", "plain", { text: "hello" })];
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "run-uuid-1", name: "Claude for Alice", run: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message is not type plain", () => {
		const msgs: readonly Message[] = [msg("m1", "human-1", "review", { text: "review body" })];
		const p = people([
			{ id: "human-1", name: "Alice", human: true },
			{ id: "run-uuid-1", name: "Claude for Alice", run: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});
});

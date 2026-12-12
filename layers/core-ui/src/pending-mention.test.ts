/** pendingAgentMention: shows "waiting" banner when an agent is mentioned but no session is active. */
import type { Message } from "@hyperidle/domain-model";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import { type People, pendingAgentMention } from "./Thread";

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
		run?: boolean;
		hasKey?: boolean;
		program?: string | null;
	}>,
): People =>
	new Map(
		entries.map((e) => [
			e.id,
			{ name: e.name, human: !e.run, run: e.run, hasKey: e.hasKey, program: e.program },
		]),
	);

describe("pendingAgentMention", () => {
	test("returns display name and why for program mention with no runner", () => {
		// Real program mention shape: identityId is "program:claude", NOT in People map
		const msgs: readonly Message[] = [
			msg("m1", "human-1", "plain", {
				text: "@claude hi",
				refs: [
					{
						kind: "mention",
						identityId: "program:claude",
						displayName: "claude",
						sourceText: "@claude",
					},
				],
			}),
		];
		const p = people([{ id: "human-1", name: "Alice" }]);
		expect(pendingAgentMention(msgs, p)).toEqual({
			displayName: "claude",
			why: "No runner is connected. Install Claude Code and sign in to it.",
		});
	});

	test("returns why when runner connected but program not signed in", () => {
		const msgs: readonly Message[] = [
			msg("m1", "human-1", "plain", {
				text: "@claude hi",
				refs: [
					{
						kind: "mention",
						identityId: "program:claude",
						displayName: "claude",
						sourceText: "@claude",
					},
				],
			}),
		];
		// Runner is connected (run row for "codex" with hasKey=true) but no "claude" program
		const p = people([
			{ id: "human-1", name: "Alice" },
			{ id: "run-1", name: "codex", run: true, hasKey: true, program: "codex" },
		]);
		expect(pendingAgentMention(msgs, p)).toEqual({
			displayName: "claude",
			why: "No claude program is signed in.",
		});
	});

	test("returns empty why when program is signed in and runner is connected", () => {
		const msgs: readonly Message[] = [
			msg("m1", "human-1", "plain", {
				text: "@claude hi",
				refs: [
					{
						kind: "mention",
						identityId: "program:claude",
						displayName: "claude",
						sourceText: "@claude",
					},
				],
			}),
		];
		const p = people([
			{ id: "human-1", name: "Alice" },
			{ id: "run-1", name: "claude", run: true, hasKey: true, program: "claude" },
		]);
		expect(pendingAgentMention(msgs, p)).toEqual({ displayName: "claude", why: "" });
	});

	test("returns null when no messages", () => {
		expect(pendingAgentMention([], new Map())).toBeNull();
	});

	test("returns null when newest message is from an agent", () => {
		const msgs: readonly Message[] = [
			msg("m1", "agent-1", "plain", {
				text: "I will help",
				refs: [],
			}),
		];
		const p = people([
			{ id: "agent-1", name: "Claude", run: true },
			{ id: "human-1", name: "Alice" },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message is from the system", () => {
		const msgs: readonly Message[] = [
			msg("m1", SYSTEM_ACTOR_ID, "plain", { text: "notice", refs: [] }),
		];
		const p = people([{ id: "human-1", name: "Alice" }]);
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
			{ id: "human-1", name: "Alice" },
			{ id: "human-2", name: "Bob" },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message has no refs", () => {
		const msgs: readonly Message[] = [msg("m1", "human-1", "plain", { text: "hello" })];
		const p = people([
			{ id: "human-1", name: "Alice" },
			{ id: "agent-1", name: "Claude", run: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});

	test("returns null when newest message is not type plain", () => {
		const msgs: readonly Message[] = [msg("m1", "human-1", "review", { text: "review body" })];
		const p = people([
			{ id: "human-1", name: "Alice" },
			{ id: "agent-1", name: "Claude", run: true },
		]);
		expect(pendingAgentMention(msgs, p)).toBeNull();
	});
});

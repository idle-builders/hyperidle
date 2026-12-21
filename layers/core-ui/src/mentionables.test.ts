/** Who the mention picker offers, what it says about each, and when it opens. */
import type { UserRow } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import { matching, mentionables, mentionedIn, typedMention } from "./mentionables";

const user = (u: Partial<UserRow> & Pick<UserRow, "id" | "name">): UserRow => ({
	kind: "ai",
	role: "member",
	status: "active",
	avatarUrl: null,
	createdAt: "2026-10-01T00:00:00.000Z",
	agentCategory: null,
	ownerUserId: null,
	health: null,
	discipline: null,
	what: null,
	teams: [],
	edges: [],
	...u,
});

describe("mentionables", () => {
	test("agents and people in one list, each saying whose they are, their craft and their load", () => {
		const users = [
			user({ id: "me", name: "Finn Olsen", kind: "human" }),
			user({ id: "b", name: "Builder", ownerUserId: "me", discipline: "Engineering" }),
			user({ id: "d", name: "Designer", ownerUserId: "maya", discipline: "Design" }),
			user({ id: "f", name: "Facilitation" }),
			user({ id: "maya", name: "Maya Chen", kind: "human", discipline: "Support" }),
			user({ id: "gone", name: "Old Hand", kind: "human", status: "inactive" }),
			user({ id: "sys", name: "System", role: "system" }),
			user({ id: "r", name: "Retired", status: "retired" }),
		];
		const list = mentionables(users, "me");
		expect(list.map((m) => [m.name, m.what, m.load])).toEqual([
			["Builder", "Your agent · Engineering", "idle"],
			["Designer", "Maya's agent · Design", "idle"],
			["Facilitation", "Agent", "idle"],
			["Maya Chen", "Person · Support", ""],
			["Old Hand", "Person", "away"],
		]);
	});

	test("names starting with what was typed come before names containing it", () => {
		const list = mentionables(
			[user({ id: "a", name: "Builder" }), user({ id: "b", name: "Rebuild bot" })],
			"me",
		);
		expect(matching(list, "bu").map((m) => m.name)).toEqual(["Builder", "Rebuild bot"]);
		expect(matching(list, "zz")).toEqual([]);
	});
});

describe("programMentionables", () => {
	test("a longer person mention wins over a program with the same prefix", () => {
		const options = mentionables([user({ id: "person", name: "Claude Smith" })], "me", true);
		expect(matching(options, "claude").map((m) => m.name)).toEqual(["claude", "Claude Smith"]);
		expect(mentionedIn("@Claude Smith can you look?", options).map((m) => m.id)).toEqual([
			"person",
		]);
		expect(mentionedIn("@claude/design can you look?", options).map((m) => m.program)).toEqual([
			"claude",
		]);
	});

	test.each([
		{ text: "@CLAUDE/Équipe-2", source: "@CLAUDE/Équipe-2", id: "program:claude" },
		{ text: "@claude/design", source: "@claude", id: "a" },
	])("uses the winning name for $text", ({ text, source, id }) => {
		const users =
			id === "a" ? [user({ id: "z", name: "Claude" }), user({ id: "a", name: "claude" })] : [];
		const result = mentionedIn(text, mentionables(users, "me", true));
		expect(result.map((mention) => [mention.id, mention.sourceText])).toEqual([[id, source]]);
	});

	test("a hidden user still takes precedence over a program with the same name", () => {
		const users = [
			user({ id: "me", name: "Claude", kind: "human" }),
			user({ id: "old", name: "Codex", status: "retired" }),
		];
		expect(mentionables(users, "me", true).map((m) => m.name)).toEqual([]);
	});

	test("offers each agent program to start a run, unless a named agent already answers to its name", () => {
		const options = mentionables([user({ id: "a", name: "Claude" })], "me", true);
		expect(options.filter((m) => m.program).map((m) => [m.name, m.what])).toEqual([
			["codex", "Starts a new Codex run"],
		]);
		expect(matching(mentionables([], "me", true), "cl").map((m) => m.name)).toEqual(["claude"]);
	});
});

describe("typedMention", () => {
	test.each([
		{ text: "@bu", caret: 3, out: { at: 0, query: "bu" } },
		{ text: "hi @Maya Ch", caret: 11, out: { at: 3, query: "Maya Ch" } },
		{ text: "hi @", caret: 4, out: { at: 3, query: "" } },
		{ text: "me@maya", caret: 7, out: null },
		{ text: "@ bu", caret: 4, out: null },
	])("$text", ({ text, caret, out }) => {
		expect(typedMention(text, caret)).toEqual(out);
	});
});

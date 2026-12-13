import type { UserRow } from "@hyperidle/domain-model";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, test } from "vitest";
import { AskPicker, askable } from "./Find";

const user = (id: string, u: Partial<UserRow> = {}): UserRow => ({
	id,
	kind: "ai",
	name: id,
	role: "member",
	status: "active",
	avatarUrl: null,
	createdAt: "2026-01-01T00:00:00.000Z",
	agentCategory: null,
	ownerUserId: null,
	health: null,
	discipline: null,
	what: null,
	teams: [],
	edges: [],
	...u,
});

describe("Ask picker", () => {
	const founder = user("me", { name: "Founder", kind: "human" });

	test.each([
		{ scenario: "on a fresh install", users: [founder] },
		{
			scenario: "while a run is live",
			users: [
				founder,
				user("claude-run-1", { name: "Claude for Founder", run: true, program: "claude" }),
			],
		},
	])("offers programs $scenario", ({ users }) => {
		const agents = askable(users, "me");
		const picker = renderToStaticMarkup(
			<AskPicker agents={agents} agent={agents[0]} disabled={false} onPick={() => {}} />,
		);
		expect(picker.match(/<option[^>]*>[^<]*<\/option>/g)).toEqual([
			'<option value="program:claude" selected="">@claude</option>',
			'<option value="program:codex">@codex</option>',
			'<option value="program:opencode">@opencode</option>',
			'<option value="program:cursor">@cursor</option>',
		]);
	});

	test("offers your oldest named agent first and leaves out retired agents", () => {
		const users = [
			user("b2", { ownerUserId: "me", createdAt: "2026-06-01T00:00:00.000Z" }),
			user("b1", { ownerUserId: "me", createdAt: "2026-01-01T00:00:00.000Z" }),
			user("shared", { ownerUserId: "other", createdAt: "2025-01-01T00:00:00.000Z" }),
			user("retired", { status: "retired" }),
		];
		expect(askable(users, "me").map((u) => u.id)).toEqual([
			"b1",
			"b2",
			"shared",
			"program:claude",
			"program:codex",
			"program:opencode",
			"program:cursor",
		]);
	});
});

/**
 * An ask — a send_message carrying a review or a question — is not a return: the run waits on the
 * answer instead of ending. Everything else send_message carries still is one.
 */
import { describe, expect, it } from "vitest";
import {
	isAsk,
	isRequiredReturnAction,
	isReturnAction,
	mcpNamespacedToolName,
	mentionsSomeone,
	shouldForceReturn,
} from "../return-actions.js";

describe("an ask is not a return", () => {
	it.each([
		["review", "send_message", { review: { title: "Ship it?" } }, true],
		["question", "mcp__hyperidle__send_message", { questionnaire: { questions: [] } }, true],
		["plain text", "send_message", { text: "Done." }, false],
		[
			"a verdict on someone else's review",
			"send_message",
			{ verdict: { decision: "approve" } },
			false,
		],
		["another tool carrying a review", "edit_task", { review: {} }, false],
	] as const)("%s", (_label, toolName, args, ask) => {
		expect(isAsk(toolName, args)).toBe(ask);
		expect(isReturnAction(toolName, args, "task-1")).toBe(
			!ask && toolName.endsWith("send_message"),
		);
		expect(isRequiredReturnAction(toolName, ["send_message"], args)).toBe(
			!ask && toolName.endsWith("send_message"),
		);
	});

	it("never forces a waiting run to return", () => {
		expect(shouldForceReturn({ returned: false, waiting: true }, 0)).toBeNull();
		expect(shouldForceReturn({ returned: false, waiting: false }, 0)).not.toBeNull();
	});
});

describe("the push to hand over names the run's own task", () => {
	it("tells the run which task to hand over and how", () => {
		const message = shouldForceReturn({ returned: false }, 0, ["edit_task"], undefined, "task-9");
		expect(message).toContain("task-9");
		expect(message).toContain("done");
	});

	it("tells the run how to ask for a review, since a plain message does not wait", () => {
		const message = shouldForceReturn(
			{ returned: false },
			0,
			["edit_task"],
			mcpNamespacedToolName,
			"task-9",
		);
		expect(message).toContain("mcp__hyperidle__send_message` with a `review`");
		expect(message).toContain("a plain message does not wait");
	});
});

describe("a message that @mentions someone asks them", () => {
	it.each([
		[
			"a handle at the start",
			"mcp__hyperidle__send_message",
			{ text: "@codex read notes.txt" },
			true,
		],
		["a handle mid-sentence", "send_message", { text: "please, @0df16c29-e560 reply" }, true],
		["no handle", "send_message", { text: "Done." }, false],
		["an email address", "send_message", { text: "mail tess@example.com" }, false],
		["another tool", "edit_task", { text: "@codex" }, false],
	] as const)("%s", (_label, toolName, args, asks) => {
		expect(mentionsSomeone(toolName, args)).toBe(asks);
	});
});

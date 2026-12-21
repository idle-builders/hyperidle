import { describe, expect, it } from "vitest";
import { decideRetry } from "../retry-policy.js";

describe("decideRetry", () => {
	const base = { outcome: "crashed", attemptCount: 0, agentId: "worker" } as const;

	it.each([
		["not logged in", "claude", 0, "account:claude", 30_000, "account"],
		["not logged in", undefined, 1, "account", 120_000, "account"],
		["not logged in", "claude", 2, "account:claude", 300_000, "account"],
		["rate limit", undefined, 99, "account", 300_000, undefined],
		["failed to connect", "codex", 0, "network:provider:codex", 30_000, undefined],
		["failed to connect", undefined, 1, "network:runner", 60_000, undefined],
		["ECONNREFUSED", "codex", 2, "network:runner", 120_000, undefined],
		["ECONNREFUSED", "codex", 3, "network:runner", 300_000, undefined],
		["ECONNREFUSED", "codex", 99, "network:runner", 300_000, undefined],
		["model is not supported when using codex", "codex", 99, "agent:worker", 3_600_000, "agent"],
	] as const)(
		"pauses for %s on %s at attempt %i",
		(errorMessage, harnessType, attemptCount, scope, backoffMs, notice) => {
			expect(decideRetry({ ...base, errorMessage, harnessType, attemptCount })).toStrictEqual({
				action: "pause",
				scope,
				backoffMs,
				notice,
			});
		},
	);

	it.each([
		[0, undefined, undefined, { action: "requeue", backoffMs: 30_000, previousError: undefined }],
		[
			1,
			"new crash",
			"old crash",
			{ action: "requeue", backoffMs: 120_000, previousError: "new crash" },
		],
		[1, "same crash", "same crash", { action: "give_up" }],
		[2, "new crash", undefined, { action: "give_up" }],
		[0, "prompt is too long", undefined, { action: "give_up" }],
	] as const)(
		"handles a run crash at attempt %i with %s after %s",
		(attemptCount, errorMessage, previousError, expected) => {
			expect(decideRetry({ ...base, attemptCount, errorMessage, previousError })).toStrictEqual(
				expected,
			);
		},
	);

	it.each([
		[0, { action: "requeue", backoffMs: 30_000 }],
		[1, { action: "give_up", failureReason: "It ran but did not finish. I stopped retrying." }],
	] as const)("handles a run that did not return at attempt %i", (attemptCount, expected) => {
		expect(
			decideRetry({
				...base,
				outcome: "not_returned",
				attemptCount,
				errorMessage: "not logged in",
			}),
		).toStrictEqual(expected);
	});
});

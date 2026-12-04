/**
 * classifyRunFailure — pure function that buckets every failed run into one of
 * four retry kinds. Test names cite the actual error name or message string the
 * harness adapters produce so the mapping stays grounded in real behavior.
 */

import { describe, expect, test } from "vitest";
import { classifyRunFailure } from "../classify-failure.js";

describe("classifyRunFailure", () => {
	describe("(d) not_returned", () => {
		test("outcome not_returned → not_returned kind", () => {
			expect(classifyRunFailure({ outcome: "not_returned" })).toBe("not_returned");
		});

		test("not_returned overrides any error name", () => {
			expect(
				classifyRunFailure({ outcome: "not_returned", errorName: "NoAvailableHarnessError" }),
			).toBe("not_returned");
		});
	});

	describe("(c) wont_fix_itself", () => {
		// NoAvailableHarnessError — provisioner.ts:972 — no harness adapters registered
		test("NoAvailableHarnessError → wont_fix_itself", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorName: "NoAvailableHarnessError" })).toBe(
				"wont_fix_itself",
			);
		});

		// NoEligibleHarnessError — provisioner.ts:970 — agent's harnessType has no matching adapter
		test("NoEligibleHarnessError → wont_fix_itself", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorName: "NoEligibleHarnessError" })).toBe(
				"wont_fix_itself",
			);
		});

		// TargetAgentNotRunnableError — provisioner.ts:933,941 — agent deactivated before run
		test("TargetAgentNotRunnableError → wont_fix_itself", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorName: "TargetAgentNotRunnableError" }),
			).toBe("wont_fix_itself");
		});

		// context_length_exceeded — Anthropic API error type for prompt too large
		test("context_length_exceeded in message → wont_fix_itself", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "prompt is too long: context_length_exceeded",
				}),
			).toBe("wont_fix_itself");
		});

		// "prompt is too long" — Anthropic API human-readable variant
		test("'prompt is too long' in message → wont_fix_itself", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "prompt is too long (142000 > 100000)",
				}),
			).toBe("wont_fix_itself");
		});

		// "input too large" — opencode / openrouter phrasing
		test("'input too large' in message → wont_fix_itself", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: "input too large for this model" }),
			).toBe("wont_fix_itself");
		});
	});

	describe("(a) account_trouble", () => {
		// "not logged in" — claude binary stderr when unauthenticated
		test("'not logged in' in message → account_trouble", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorMessage: "Error: not logged in" })).toBe(
				"account_trouble",
			);
		});

		// "Authentication" — common auth prefix from API SDKs
		test("'authentication' in message → account_trouble", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "AuthenticationError: invalid authentication credentials",
				}),
			).toBe("account_trouble");
		});

		// "invalid api key" — API gateway error
		test("'invalid api key' in message → account_trouble", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: "Invalid API Key provided" }),
			).toBe("account_trouble");
		});

		// "rate_limit_error" — Anthropic API error type
		test("'rate_limit_error' in message → account_trouble", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "rate_limit_error: too many requests",
				}),
			).toBe("account_trouble");
		});

		// "overloaded_error" — Anthropic API error type for overloaded
		test("'overloaded_error' in message → account_trouble", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "overloaded_error: API overloaded",
				}),
			).toBe("account_trouble");
		});

		// "quota" — out of credits / quota exceeded
		test("'quota' in message → account_trouble", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "insufficient_quota: account quota exceeded",
				}),
			).toBe("account_trouble");
		});
	});

	describe("(b) likely_temporary", () => {
		test("crashed with no error info → likely_temporary", () => {
			expect(classifyRunFailure({ outcome: "crashed" })).toBe("likely_temporary");
		});

		test("crashed with unknown error name → likely_temporary", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorName: "ECONNRESET" })).toBe(
				"likely_temporary",
			);
		});

		test("crashed with network error → likely_temporary", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: "fetch failed: ECONNREFUSED" }),
			).toBe("likely_temporary");
		});

		test("crashed with 500 error → likely_temporary", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorMessage: "server error 500" })).toBe(
				"likely_temporary",
			);
		});
	});
});

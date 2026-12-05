/**
 * classifyRunFailure — pure function that buckets every failed run into one of
 * six retry kinds. Test names cite the actual error name or message string the
 * harness adapters produce so the mapping stays grounded in real behavior.
 */

import { describe, expect, test } from "vitest";
import {
	CLAUDE_INVALID_API_KEY,
	CLAUDE_NOT_LOGGED_IN,
} from "../__testing__/harness-errors/claude.js";
import {
	CODEX_API_MODEL_NOT_SUPPORTED,
	CODEX_AUTH_REJECTED,
	CODEX_WS_CONNECT_FAIL,
} from "../__testing__/harness-errors/codex.js";
import {
	CURSOR_INVALID_API_KEY,
	CURSOR_UNREACHABLE,
} from "../__testing__/harness-errors/cursor-agent.js";
import { OPENCODE_USER_NOT_FOUND } from "../__testing__/harness-errors/opencode.js";
import { classifyRunFailure, isRunNoRetry } from "../classify-failure.js";

describe("classifyRunFailure", () => {
	describe("not_returned", () => {
		test("outcome not_returned → not_returned kind", () => {
			expect(classifyRunFailure({ outcome: "not_returned" }).kind).toBe("not_returned");
		});

		test("not_returned overrides any error name", () => {
			expect(
				classifyRunFailure({ outcome: "not_returned", errorName: "NoAvailableHarnessError" }).kind,
			).toBe("not_returned");
		});
	});

	describe("agent — harness not installed or agent deactivated", () => {
		// NoAvailableHarnessError — provisioner.ts — no harness adapters registered
		test("NoAvailableHarnessError → agent", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorName: "NoAvailableHarnessError" }).kind,
			).toBe("agent");
		});

		// NoEligibleHarnessError — provisioner.ts — agent's harnessType has no matching adapter
		test("NoEligibleHarnessError → agent", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorName: "NoEligibleHarnessError" }).kind,
			).toBe("agent");
		});

		// TargetAgentNotRunnableError — provisioner.ts — agent deactivated before run
		test("TargetAgentNotRunnableError → agent", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorName: "TargetAgentNotRunnableError" }).kind,
			).toBe("agent");
		});

		// codex: API rejects unsupported model — bad model never self-corrects (harness-errors/codex.ts)
		test("codex API model-not-supported error → agent", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: CODEX_API_MODEL_NOT_SUPPORTED })
					.kind,
			).toBe("agent");
		});
	});

	describe("account — signed out or key invalid (real harness captures)", () => {
		// claude binary: "Not logged in · Please run /login"
		test("claude not-logged-in stderr → account", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: CLAUDE_NOT_LOGGED_IN }).kind,
			).toBe("account");
		});

		// claude binary: "Invalid API key · Fix external API key"
		test("claude invalid-api-key stderr → account", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: CLAUDE_INVALID_API_KEY }).kind,
			).toBe("account");
		});

		// cursor-agent: "Warning: The provided API key is invalid."
		test("cursor-agent invalid-api-key stderr → account", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: CURSOR_INVALID_API_KEY }).kind,
			).toBe("account");
		});

		// opencode: "User not found." via session.error
		test("opencode user-not-found session.error → account", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: OPENCODE_USER_NOT_FOUND }).kind,
			).toBe("account");
		});

		// codex: "401 Unauthorized"
		test("codex 401-unauthorized stderr → account", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: CODEX_AUTH_REJECTED }).kind,
			).toBe("account");
		});
	});

	describe("rate_limit — temporary throttle or overloaded", () => {
		// Anthropic API error type for rate limiting
		test("'rate_limit_error' in message → rate_limit", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "rate_limit_error: too many requests",
				}).kind,
			).toBe("rate_limit");
		});

		// Anthropic API error type for overloaded
		test("'overloaded_error' in message → rate_limit", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "overloaded_error: API overloaded",
				}).kind,
			).toBe("rate_limit");
		});

		test("'too many requests' in message → rate_limit", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "HTTP 429: too many requests",
				}).kind,
			).toBe("rate_limit");
		});
	});

	describe("network — runner or provider unreachable (real harness captures)", () => {
		// codex: ws-fail alone is a provider network error (no auth info yet)
		test("codex ws-connect-fail stderr alone → network/provider", () => {
			const r = classifyRunFailure({ outcome: "crashed", errorMessage: CODEX_WS_CONNECT_FAIL });
			expect(r.kind).toBe("network");
			expect(r.networkSubkind).toBe("provider");
		});

		// codex signed-out: ws-fail prints FIRST, 401 prints LATER.
		// Provisioner now joins all buffered stderr lines; account must win over network.
		test("codex signed-out sequence (ws-fail \\n 401) → account", () => {
			const joined = `${CODEX_WS_CONNECT_FAIL}\n${CODEX_AUTH_REJECTED}`;
			expect(classifyRunFailure({ outcome: "crashed", errorMessage: joined }).kind).toBe("account");
		});

		// cursor-agent: "Failed to reach the Cursor API..." → provider scope
		test("cursor-agent unreachable stderr → network/provider", () => {
			const r = classifyRunFailure({ outcome: "crashed", errorMessage: CURSOR_UNREACHABLE });
			expect(r.kind).toBe("network");
			expect(r.networkSubkind).toBe("provider");
		});

		test("ECONNREFUSED → network/runner", () => {
			const r = classifyRunFailure({
				outcome: "crashed",
				errorMessage: "fetch failed: ECONNREFUSED",
			});
			expect(r.kind).toBe("network");
			expect(r.networkSubkind).toBe("runner");
		});

		test("ECONNRESET → network/runner", () => {
			const r = classifyRunFailure({
				outcome: "crashed",
				errorMessage: "socket error: ECONNRESET",
			});
			expect(r.kind).toBe("network");
			expect(r.networkSubkind).toBe("runner");
		});

		test("ENOTFOUND → network/runner", () => {
			const r = classifyRunFailure({
				outcome: "crashed",
				errorMessage: "getaddrinfo ENOTFOUND api.example.com",
			});
			expect(r.kind).toBe("network");
			expect(r.networkSubkind).toBe("runner");
		});
	});

	describe("run — unknown crash or context too large", () => {
		test("crashed with no error info → run", () => {
			expect(classifyRunFailure({ outcome: "crashed" }).kind).toBe("run");
		});

		test("crashed with unknown error name → run", () => {
			expect(classifyRunFailure({ outcome: "crashed", errorName: "ENOENT" }).kind).toBe("run");
		});

		test("crashed with 500 error → run", () => {
			expect(
				classifyRunFailure({ outcome: "crashed", errorMessage: "server error 500" }).kind,
			).toBe("run");
		});

		// context_length_exceeded is a run failure, not an agent one
		test("context_length_exceeded in message → run", () => {
			expect(
				classifyRunFailure({
					outcome: "crashed",
					errorMessage: "prompt is too long: context_length_exceeded",
				}).kind,
			).toBe("run");
		});
	});

	describe("isRunNoRetry — context too large means no retries", () => {
		test("context_length_exceeded → no retry", () => {
			expect(isRunNoRetry("prompt is too long: context_length_exceeded")).toBe(true);
		});

		test("'prompt is too long' → no retry", () => {
			expect(isRunNoRetry("prompt is too long (142000 > 100000)")).toBe(true);
		});

		test("'input too large' → no retry", () => {
			expect(isRunNoRetry("input too large for this model")).toBe(true);
		});

		test("unknown crash → retry allowed", () => {
			expect(isRunNoRetry("some unknown error")).toBe(false);
		});

		test("undefined → retry allowed", () => {
			expect(isRunNoRetry(undefined)).toBe(false);
		});
	});
});

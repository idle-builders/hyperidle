/**
 * Classify a failed agent run into one of six retry kinds.
 *
 * Pure function: takes the outcome and any available error info, returns kind.
 * Callers decide what to retry and what to pause; this function only classifies.
 *
 * Error-message patterns are grounded in real captures from each installed harness
 * (see __testing__/harness-errors/ for the exact texts and capture details).
 */

export type FailureKind = "account" | "rate_limit" | "network" | "agent" | "run" | "not_returned";

/**
 * When kind is "network", whether the failure is at the provider (Cursor API, OpenAI WS, …)
 * or at the runner's connection to the HyperIdle server.
 * Absent when kind is not "network".
 */
export type NetworkSubkind = "runner" | "provider";

export interface RunFailureInput {
	/** The session outcome from the harness adapter or the provisioner. */
	readonly outcome: "crashed" | "not_returned";
	/** Error.name from an admission-time thrown error (e.g. "NoAvailableHarnessError"). */
	readonly errorName?: string;
	/**
	 * All harness-stream error messages joined with "\n", captured before the
	 * retry decision. Joining all lines (not just the first) prevents the first
	 * transient line (e.g. a WebSocket connect failure) from masking a later
	 * definitive line (e.g. 401 Unauthorized).
	 */
	readonly errorMessage?: string;
}

export interface RunFailureResult {
	readonly kind: FailureKind;
	/** Populated only when kind === "network". */
	readonly networkSubkind?: NetworkSubkind;
}

/**
 * Classify a failed run for retry policy.
 *
 * (a) account — signed out or auth rejected, out of credit or quota.
 *     Pause every run on that harness login. Never give up.
 * (b) rate_limit — temporary throttle (rate-limit or overloaded).
 *     Pause that account for the wait the error gives. Never give up.
 * (c) network — runner or provider unreachable.
 *     Pause affected runs. Never give up.
 * (d) agent — no matching harness program, model unavailable on this computer.
 *     Pause that agent. Resume when setup changes.
 * (e) run — unknown crash, program crashed at start, context too large.
 *     Retry up to 3 attempts; context-too-large means 0 retries.
 * (f) not_returned — agent ran but did not answer.
 *     Retry once with a reminder, then one note.
 */
export function classifyRunFailure(input: RunFailureInput): RunFailureResult {
	if (input.outcome === "not_returned") return { kind: "not_returned" };

	const name = input.errorName ?? "";
	const msg = (input.errorMessage ?? "").toLowerCase();

	// (d) agent — no harness adapter or program not installed, agent deactivated
	//   also: bad model — API rejects an unsupported model (harness-errors/codex.ts);
	//   a bad model never self-corrects, so no retry
	if (
		name === "NoAvailableHarnessError" ||
		name === "NoEligibleHarnessError" ||
		name === "TargetAgentNotRunnableError" ||
		msg.includes("is not supported when using codex")
	) {
		return { kind: "agent" };
	}

	// (a) account — signed out or authentication rejected
	// Sources: claude="Not logged in · Please run /login" via stdout result is_error (harness-errors/claude.ts),
	//   cursor-agent="Warning: The provided API key is invalid." (harness-errors/cursor-agent.ts),
	//   opencode="User not found." (harness-errors/opencode.ts),
	//   codex="unexpected status 401 Unauthorized" (harness-errors/codex.ts),
	//   Anthropic API: insufficient_quota / out_of_credits
	if (
		msg.includes("not logged in") ||
		msg.includes("not signed in") ||
		msg.includes("invalid api key") ||
		msg.includes("api key is invalid") ||
		msg.includes("user not found") ||
		msg.includes("unauthorized") ||
		msg.includes("insufficient_quota") ||
		msg.includes("out of credit")
	) {
		return { kind: "account" };
	}

	// (b) rate_limit — temporary throttle or overloaded
	// Sources: Anthropic API error types https://docs.anthropic.com/en/api/errors —
	//   "rate_limit_error", "overloaded_error"; generic HTTP 429 text; Retry-After header
	//   value embedded in provider error responses.
	if (
		msg.includes("rate_limit_error") ||
		msg.includes("rate limit") ||
		msg.includes("overloaded_error") ||
		msg.includes("retry-after") ||
		msg.includes("too many requests")
	) {
		return { kind: "rate_limit" };
	}

	// (c) network — runner or provider unreachable
	// Provider-specific patterns → networkSubkind "provider" (pauses that harness's scope):
	//   codex: "failed to connect to Responses WebSocket" (harness-errors/codex.ts)
	//   cursor-agent: "Failed to reach the Cursor API" (harness-errors/cursor-agent.ts)
	// Generic node.js/fetch errors → networkSubkind "runner" (pauses the whole runner):
	//   ECONNREFUSED, ECONNRESET, ETIMEDOUT, EHOSTUNREACH, fetch failed, socket hang up,
	//   ENOTFOUND (DNS lookup failure — node.js code, more specific than bare "dns")
	if (msg.includes("failed to connect") || msg.includes("failed to reach")) {
		return { kind: "network", networkSubkind: "provider" };
	}
	if (
		msg.includes("econnrefused") ||
		msg.includes("econnreset") ||
		msg.includes("etimedout") ||
		msg.includes("ehostunreach") ||
		msg.includes("enotfound") ||
		msg.includes("fetch failed") ||
		msg.includes("connection refused") ||
		msg.includes("network error") ||
		msg.includes("socket hang up")
	) {
		return { kind: "network", networkSubkind: "runner" };
	}

	// (e) run — unknown crash, timeout, context too large
	return { kind: "run" };
}

/**
 * True when a run-kind failure should not be retried.
 * Context too large cannot be fixed by retrying; the same run will fail again.
 * Sources: OpenAI API "context_length_exceeded"; claude CLI "prompt is too long";
 * generic provider message "input too large".
 */
export function isRunNoRetry(errorMessage: string | undefined): boolean {
	const msg = (errorMessage ?? "").toLowerCase();
	return (
		msg.includes("context_length_exceeded") ||
		msg.includes("prompt is too long") ||
		msg.includes("input too large")
	);
}

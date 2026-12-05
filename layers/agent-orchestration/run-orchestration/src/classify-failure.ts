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

export interface RunFailureInput {
	/** The session outcome from the harness adapter or the provisioner. */
	readonly outcome: "crashed" | "not_returned";
	/** Error.name from an admission-time thrown error (e.g. "NoAvailableHarnessError"). */
	readonly errorName?: string;
	/** Error.message or first harness-stream error message captured at retry decision time. */
	readonly errorMessage?: string;
}

export interface RunFailureResult {
	readonly kind: FailureKind;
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
	if (
		name === "NoAvailableHarnessError" ||
		name === "NoEligibleHarnessError" ||
		name === "TargetAgentNotRunnableError"
	) {
		return { kind: "agent" };
	}

	// (a) account — signed out or authentication rejected
	// Real captures: claude="Not logged in", cursor-agent="api key is invalid"
	// opencode="user not found", codex="401 unauthorized"
	if (
		msg.includes("not logged in") ||
		msg.includes("not signed in") ||
		msg.includes("invalid api key") ||
		msg.includes("api key is invalid") ||
		msg.includes("user not found") ||
		msg.includes("unauthorized") ||
		msg.includes("authentication") ||
		msg.includes("insufficient_quota") ||
		msg.includes("out of credit")
	) {
		return { kind: "account" };
	}

	// (b) rate_limit — temporary throttle or overloaded
	if (
		msg.includes("rate_limit_error") ||
		msg.includes("rate limit") ||
		msg.includes("overloaded_error") ||
		msg.includes("overloaded") ||
		msg.includes("retry-after") ||
		msg.includes("too many requests")
	) {
		return { kind: "rate_limit" };
	}

	// (c) network — runner or provider unreachable
	// Real captures: codex="failed to connect to responses websocket"
	// cursor-agent="failed to reach the cursor api"
	if (
		msg.includes("econnrefused") ||
		msg.includes("econnreset") ||
		msg.includes("etimedout") ||
		msg.includes("ehostunreach") ||
		msg.includes("fetch failed") ||
		msg.includes("failed to connect") ||
		msg.includes("failed to reach") ||
		msg.includes("connection refused") ||
		msg.includes("network error") ||
		msg.includes("dns") ||
		msg.includes("socket hang up")
	) {
		return { kind: "network" };
	}

	// (e) run — unknown crash, timeout, context too large
	return { kind: "run" };
}

/**
 * True when a run-kind failure should not be retried.
 * Context too large cannot be fixed by retrying; the same run will fail again.
 */
export function isRunNoRetry(errorMessage: string | undefined): boolean {
	const msg = (errorMessage ?? "").toLowerCase();
	return (
		msg.includes("context_length_exceeded") ||
		msg.includes("prompt is too long") ||
		msg.includes("input too large")
	);
}

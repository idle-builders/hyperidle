/**
 * Classify a failed agent run into one of four retry kinds.
 *
 * Pure function: takes the outcome and any available error info, returns a kind.
 * Callers decide what to retry; this function only classifies.
 */

export type FailureKind =
	| "account_trouble"
	| "likely_temporary"
	| "wont_fix_itself"
	| "not_returned";

export interface RunFailureInput {
	/** The session outcome from the harness adapter or the provisioner. */
	readonly outcome: "crashed" | "not_returned";
	/** Error.name from an admission-time thrown error (e.g. "NoAvailableHarnessError"). */
	readonly errorName?: string;
	/** Error.message or session notes excerpt available at retry decision time. */
	readonly errorMessage?: string;
}

/**
 * Classify a failed run for retry policy.
 *
 * (a) account_trouble — auth rejected, quota/rate-limit, overloaded; pause all and re-check.
 * (b) likely_temporary — network, 5xx, unknown crash; retry up to 3 attempts with backoff.
 * (c) wont_fix_itself — no harness, context too large, deactivated agent; no retry.
 * (d) not_returned — agent ran but did not answer; retry once with reminder, then (c).
 */
export function classifyRunFailure(input: RunFailureInput): FailureKind {
	if (input.outcome === "not_returned") return "not_returned";

	const name = input.errorName ?? "";
	const msg = (input.errorMessage ?? "").toLowerCase();

	// (c) won't fix itself — no matching harness adapter or agent deactivated
	if (
		name === "NoAvailableHarnessError" ||
		name === "NoEligibleHarnessError" ||
		name === "TargetAgentNotRunnableError"
	) {
		return "wont_fix_itself";
	}

	// (c) won't fix itself — context or prompt too large
	if (
		msg.includes("context_length_exceeded") ||
		msg.includes("prompt is too long") ||
		msg.includes("input too large")
	) {
		return "wont_fix_itself";
	}

	// (a) account trouble — authentication, quota, rate-limit, overloaded
	if (
		msg.includes("not logged in") ||
		msg.includes("not signed in") ||
		msg.includes("authentication") ||
		msg.includes("invalid api key") ||
		msg.includes("rate_limit_error") ||
		msg.includes("rate limit") ||
		msg.includes("overloaded_error") ||
		msg.includes("overloaded") ||
		msg.includes("quota") ||
		msg.includes("insufficient_quota")
	) {
		return "account_trouble";
	}

	// (b) likely temporary — network, 5xx, unknown crash
	return "likely_temporary";
}

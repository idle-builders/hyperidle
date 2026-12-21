import { classifyRunFailure, isRunNoRetry, type RunFailureInput } from "./classify-failure.js";

/** Backoff ladders (ms, indexed by attempt count; last entry caps). */
const ACCOUNT_BACKOFF_MS = [30_000, 120_000, 300_000] as const;
const NETWORK_BACKOFF_MS = [30_000, 60_000, 120_000, 300_000] as const;
const RUN_BACKOFF_MS = [30_000, 120_000, 600_000] as const;
const NOT_RETURNED_BACKOFF_MS = 30_000;
// @lore: AGENT_BACKOFF_MS — 1-hour retry for agent-deactivated; long enough that a human can fix the setup
const AGENT_BACKOFF_MS = 60 * 60_000;
// @lore: RUN_GIVE_UP_AFTER — 3 total attempts (attempt 0, 1, 2); give up when attemptCount reaches this
const RUN_GIVE_UP_AFTER = 2;

type RetryDecision =
	| {
			action: "pause";
			// "account" requests the configured harness when the event supplied none.
			scope:
				| "account"
				| `account:${string}`
				| "network:runner"
				| `network:provider:${string}`
				| `agent:${string}`;
			backoffMs: number;
			notice: "account" | "agent" | undefined;
	  }
	| { action: "requeue"; backoffMs: number; previousError?: string }
	| { action: "give_up"; failureReason?: string };

interface RetryInput extends RunFailureInput {
	agentId: string;
	harnessType?: string;
	attemptCount: number;
	previousError?: string;
}

function backoff(ladder: readonly [number, ...number[]], attemptCount: number): number {
	const last = ladder.length - 1;
	return ladder[Math.min(attemptCount, last)] ?? ladder.at(-1) ?? ladder[0];
}

export function decideRetry(input: RetryInput): RetryDecision {
	const { agentId, harnessType, attemptCount, errorMessage, previousError } = input;
	const { kind, networkSubkind } = classifyRunFailure(input);
	switch (kind) {
		case "account":
		case "rate_limit":
			return {
				action: "pause",
				scope: harnessType === undefined ? "account" : `account:${harnessType}`,
				backoffMs: backoff(ACCOUNT_BACKOFF_MS, attemptCount),
				notice: kind === "account" ? "account" : undefined,
			};
		case "network":
			return {
				action: "pause",
				scope:
					networkSubkind === "provider" && harnessType
						? `network:provider:${harnessType}`
						: "network:runner",
				backoffMs: backoff(NETWORK_BACKOFF_MS, attemptCount),
				notice: undefined,
			};
		case "agent":
			return {
				action: "pause",
				scope: `agent:${agentId}`,
				backoffMs: AGENT_BACKOFF_MS,
				notice: "agent",
			};
		case "not_returned":
			return attemptCount >= 1
				? { action: "give_up", failureReason: "It ran but did not finish. I stopped retrying." }
				: { action: "requeue", backoffMs: NOT_RETURNED_BACKOFF_MS };
		case "run": {
			const sameErrorTwice = previousError !== undefined && previousError === errorMessage;
			if (sameErrorTwice || isRunNoRetry(errorMessage) || attemptCount >= RUN_GIVE_UP_AFTER) {
				return { action: "give_up" };
			}
			return {
				action: "requeue",
				backoffMs: backoff(RUN_BACKOFF_MS, attemptCount),
				previousError: errorMessage,
			};
		}
	}
}

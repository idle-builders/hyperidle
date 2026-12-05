/**
 * Atomic pause-and-probe state for the agent-layer drain.
 *
 * A scope is a string key: "account:<harnessType>", "network:runner",
 * "network:provider:<harnessType>", or "agent:<agentId>".
 *
 * @lore: atomic probe open — checkAndOpenProbe inspects ALL scopes before opening any probe; avoids the short-circuit bug where an expired scope opened a probe while a later still-paused scope blocked the actual run
 */

export interface ScopeEntry {
	retryAt: number;
	firstPausedAt: number;
	noticeSent: boolean;
	triggerAgentId: string;
	/** requestId of the in-flight probe, or null when no probe is open. */
	probeRequestId: string | null;
}

export class ScopePauses {
	readonly #map = new Map<string, ScopeEntry>();

	pause(scope: string, backoffMs: number, agentId: string, now = Date.now()): void {
		const existing = this.#map.get(scope);
		this.#map.set(scope, {
			retryAt: now + backoffMs,
			firstPausedAt: existing?.firstPausedAt ?? now,
			noticeSent: existing?.noticeSent ?? false,
			triggerAgentId: agentId,
			probeRequestId: null, // reset probe on re-pause (capped backoff starts fresh wait)
		});
	}

	/**
	 * Atomically check whether a request can proceed and open probes on any
	 * paused-but-expired scopes.
	 *
	 * Phase 1 (pure): checks every scope for a blocking condition.
	 * Phase 2 (side effect): opens probes only when no scope blocks.
	 *
	 * A scope blocks when its timer has not lapsed, or its timer lapsed but
	 * another request's probe is already in-flight. A scope this requestId
	 * already probed (re-drained request) is never a blocker for itself.
	 *
	 * Returns false when blocked (no probe opened).
	 * Returns true and opens probes on expired scopes when the request can run.
	 */
	checkAndOpenProbe(scopes: readonly string[], requestId: string, now = Date.now()): boolean {
		// Phase 1: pure check — no side effects
		for (const scope of scopes) {
			const entry = this.#map.get(scope);
			if (!entry) continue;
			if (now < entry.retryAt) return false; // timer not lapsed
			// Timer lapsed: blocked only if someone else's probe is in-flight
			if (entry.probeRequestId !== null && entry.probeRequestId !== requestId) return false;
		}
		// Phase 2: open probes on expired scopes for this request
		for (const scope of scopes) {
			const entry = this.#map.get(scope);
			if (!entry) continue;
			if (entry.probeRequestId === null) {
				entry.probeRequestId = requestId;
			}
		}
		return true;
	}

	/**
	 * Release all probes owned by this requestId without clearing any scope.
	 *
	 * Call when a probe run ends in any way other than a same-scope failure:
	 * a different failure kind (run, agent, not_returned), an admission failure
	 * that prevented the run from starting, or when the request was blocked by
	 * a later scope (should not happen with the atomic open, but safe to call).
	 */
	releaseProbe(requestId: string): void {
		for (const entry of this.#map.values()) {
			if (entry.probeRequestId === requestId) {
				entry.probeRequestId = null;
			}
		}
	}

	/**
	 * Clear scopes whose probe was resolved by a successful run.
	 *
	 * Rules (brief § Fix 1):
	 * - account:<ht>: cleared only when harnessType matches ht.
	 * - network:runner: always cleared.
	 * - network:provider:<ht>: cleared only when harnessType matches ht.
	 * - Any other scope this request probed: probe released, scope kept.
	 */
	probeSucceeded(requestId: string, harnessType?: string): void {
		for (const [key, entry] of this.#map) {
			if (entry.probeRequestId !== requestId) continue;
			if (key === "network:runner") {
				this.#map.delete(key);
			} else if (
				harnessType &&
				(key === `account:${harnessType}` || key === `network:provider:${harnessType}`)
			) {
				this.#map.delete(key);
			} else {
				// Different harness or unrecognised scope: release probe, keep scope.
				entry.probeRequestId = null;
			}
		}
	}

	get(scope: string): ScopeEntry | undefined {
		return this.#map.get(scope);
	}

	delete(scope: string): void {
		this.#map.delete(scope);
	}

	entries(): IterableIterator<[string, ScopeEntry]> {
		return this.#map.entries();
	}
}

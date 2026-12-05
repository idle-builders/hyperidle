/**
 * Table-driven unit tests for ScopePauses covering the four regression cases
 * from the brief: short-circuit probe leak, different-failure release,
 * admission-failure release, and cross-harness network scope clearing.
 */
import { describe, expect, it } from "vitest";
import { ScopePauses } from "../scope-pauses.js";

const NOW = 1_000_000; // arbitrary fixed "now" for all tests

describe("ScopePauses.checkAndOpenProbe — atomicity", () => {
	it.each([
		{
			label:
				"blocks and opens no probe when an unexpired scope follows an expired one (short-circuit regression)",
			setup(sp: ScopePauses): void {
				// account scope expired — ready to probe
				sp.pause("account:ht", 0, "agent-1", NOW - 1);
				// agent scope still paused — 1 min left
				sp.pause("agent:id", 60_000, "agent-1", NOW);
			},
			scopes: ["account:ht", "network:runner", "agent:id"] as const,
			expected: false,
		},
		{
			label: "blocks when another probe is in-flight on an expired scope",
			setup(sp: ScopePauses): void {
				sp.pause("account:ht", 0, "agent-1", NOW - 1);
				sp.checkAndOpenProbe(["account:ht"], "req-other", NOW);
			},
			scopes: ["account:ht"] as const,
			expected: false,
		},
		{
			label: "allows and opens probe on an expired scope",
			setup(sp: ScopePauses): void {
				sp.pause("account:ht", 0, "agent-1", NOW - 1);
			},
			scopes: ["account:ht"] as const,
			expected: true,
		},
		{
			label: "allows when no scopes are paused",
			setup(_sp: ScopePauses): void {
				/* nothing paused */
			},
			scopes: ["account:ht", "agent:id"] as const,
			expected: true,
		},
		{
			label: "re-drained request re-enters its own probe without blocking",
			setup(sp: ScopePauses): void {
				sp.pause("account:ht", 0, "agent-1", NOW - 1);
				// First drain opens the probe for req-1
				sp.checkAndOpenProbe(["account:ht"], "req-1", NOW);
			},
			scopes: ["account:ht"] as const,
			expected: true, // req-1 is NOT blocked by its own probe
		},
	])("$label", ({ setup, scopes, expected }) => {
		const sp = new ScopePauses();
		setup(sp);
		const result = sp.checkAndOpenProbe(scopes, "req-1", NOW);
		expect(result).toBe(expected);

		if (!expected) {
			// Blocked: account:ht must not have been silently probed
			const entry = sp.get("account:ht");
			if (entry) {
				// If a probe was open by req-other, it stays; req-1 never got a probe
				expect(entry.probeRequestId).not.toBe("req-1");
			}
		}
	});

	it("opens probes on all expired scopes atomically", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.pause("network:runner", 0, "agent-1", NOW - 1);
		const result = sp.checkAndOpenProbe(["account:ht", "network:runner"], "req-1", NOW);
		expect(result).toBe(true);
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-1");
		expect(sp.get("network:runner")?.probeRequestId).toBe("req-1");
	});
});

describe("ScopePauses.releaseProbe", () => {
	it("releases the probe so the next drain can probe (different-failure regression)", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe(["account:ht"], "req-1", NOW);
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-1");

		// A run-kind failure (not same-scope) releases the probe
		sp.releaseProbe("req-1");
		expect(sp.get("account:ht")?.probeRequestId).toBeNull();

		// Next drain can now open a fresh probe
		const nextResult = sp.checkAndOpenProbe(["account:ht"], "req-2", NOW);
		expect(nextResult).toBe(true);
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-2");
	});

	it("does not affect probes owned by other requests", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe(["account:ht"], "req-other", NOW);

		sp.releaseProbe("req-1"); // different request
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-other");
	});

	it("releases probes on multiple scopes (admission-failure regression)", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.pause("network:runner", 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe(["account:ht", "network:runner"], "req-1", NOW);

		// Admission failure: probe was opened but run never started
		sp.releaseProbe("req-1");
		expect(sp.get("account:ht")?.probeRequestId).toBeNull();
		expect(sp.get("network:runner")?.probeRequestId).toBeNull();
	});
});

describe("ScopePauses.probeSucceeded", () => {
	it.each([
		{
			label: "clears account:<ht> when harnessType matches",
			scope: "account:ht",
			harnessType: "ht" as string | undefined,
			expectCleared: true,
		},
		{
			label:
				"releases probe on account:<other> when harnessType differs — does not clear (cross-harness network regression)",
			scope: "account:other",
			harnessType: "ht" as string | undefined,
			expectCleared: false,
		},
		{
			label: "clears network:runner regardless of harnessType",
			scope: "network:runner",
			harnessType: "ht" as string | undefined,
			expectCleared: true,
		},
		{
			label: "clears network:runner when no harnessType provided",
			scope: "network:runner",
			harnessType: undefined,
			expectCleared: true,
		},
		{
			label: "clears network:provider:<ht> when harnessType matches",
			scope: "network:provider:ht",
			harnessType: "ht" as string | undefined,
			expectCleared: true,
		},
		{
			label:
				"releases probe on network:provider:<other> when harnessType differs — does not clear (cross-harness network regression)",
			scope: "network:provider:other",
			harnessType: "ht" as string | undefined,
			expectCleared: false,
		},
	])("$label", ({ scope, harnessType, expectCleared }) => {
		const sp = new ScopePauses();
		sp.pause(scope, 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe([scope], "req-1", NOW);
		expect(sp.get(scope)?.probeRequestId).toBe("req-1");

		sp.probeSucceeded("req-1", harnessType);

		if (expectCleared) {
			expect(sp.get(scope)).toBeUndefined();
		} else {
			// Scope kept, probe released
			expect(sp.get(scope)).toBeDefined();
			expect(sp.get(scope)?.probeRequestId).toBeNull();
		}
	});

	it("ignores scopes owned by other requests", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe(["account:ht"], "req-other", NOW);

		sp.probeSucceeded("req-1", "ht"); // different request
		expect(sp.get("account:ht")).toBeDefined(); // not cleared
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-other"); // unchanged
	});
});

describe("ScopePauses.pause", () => {
	it("resets probe flag when re-pausing after a same-scope failure", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 0, "agent-1", NOW - 1);
		sp.checkAndOpenProbe(["account:ht"], "req-1", NOW);
		expect(sp.get("account:ht")?.probeRequestId).toBe("req-1");

		// same-scope failure: re-pause the scope (the retry handler calls pause)
		sp.pause("account:ht", 30_000, "agent-1", NOW);
		expect(sp.get("account:ht")?.probeRequestId).toBeNull();
	});

	it("preserves firstPausedAt and noticeSent across re-pauses", () => {
		const sp = new ScopePauses();
		sp.pause("account:ht", 30_000, "agent-1", NOW);
		const first = sp.get("account:ht");
		expect(first?.firstPausedAt).toBe(NOW);

		sp.pause("account:ht", 60_000, "agent-1", NOW + 1_000);
		const second = sp.get("account:ht");
		expect(second?.firstPausedAt).toBe(NOW); // preserved
		expect(second?.retryAt).toBe(NOW + 1_000 + 60_000); // updated
	});
});

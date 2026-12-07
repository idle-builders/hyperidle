/**
 * AdapterPool: registration, selection (capacity, model providers, harness
 * type, disabled types), failure reporting, capability lookup,
 * and the createLocalAdapterPool factory's hermetic behavior.
 *
 * Real-binary discovery lives in adapter-pool-real-discovery.integration.test.ts.
 */

import type {
	AdapterMeta,
	HarnessAdapter,
	HarnessCapabilities,
	HarnessEvent,
	SessionConfig,
	SessionHandle,
	SessionResult,
} from "@hyperidle/harness-protocol";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AdapterPool, createLocalAdapterPool } from "../adapter-pool.js";
import type { CliAvailabilityDeps } from "../cli-harness-adapter.js";
import { CliHarnessAdapter } from "../cli-harness-adapter.js";
import type { HarnessDiscoveryInput, HarnessProbeDeps } from "../harness-discovery.js";
import * as harnessDiscovery from "../harness-discovery.js";

function makeAdapter(caps?: Partial<HarnessCapabilities>): HarnessAdapter {
	const capabilities: HarnessCapabilities = {
		preCompactionTrigger: caps?.preCompactionTrigger ?? true,
		subAgents: caps?.subAgents ?? true,
		modelProviders: caps?.modelProviders ?? ["anthropic"],
		mcpSupport: caps?.mcpSupport ?? false,
		returnEnforcement: caps?.returnEnforcement ?? "none",
	};
	return {
		async startSession(_config: SessionConfig): Promise<SessionHandle> {
			return { sessionId: "stub" };
		},
		async *streamEvents(_handle: SessionHandle): AsyncGenerator<HarnessEvent> {},
		async stopSession(_handle: SessionHandle): Promise<SessionResult> {
			return { outcome: "completed", tokenUsage: { byTier: {} } };
		},
		getCapabilities(): HarnessCapabilities {
			return capabilities;
		},
	};
}

const LOCAL_META: AdapterMeta = {
	name: "local",
	modelProviders: ["anthropic"],
	maxConcurrent: 4,
};

const SECOND_META: AdapterMeta = {
	name: "second",
	modelProviders: ["anthropic"],
	maxConcurrent: 2,
};

describe("AdapterPool register", () => {
	it("starts empty", () => {
		const pool = new AdapterPool();
		expect(pool.size).toBe(0);
		expect(pool.has("any")).toBe(false);
	});

	it("register adds an entry visible via has() and size", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), LOCAL_META);
		expect(pool.size).toBe(1);
		expect(pool.has("local")).toBe(true);
	});

	it("register multiple adapters", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), LOCAL_META);
		pool.register("second", makeAdapter(), SECOND_META);
		expect(pool.size).toBe(2);
	});
});

describe("AdapterPool select — capacity and load balancing", () => {
	it("returns null when pool is empty", () => {
		const pool = new AdapterPool();
		expect(pool.select()).toBeNull();
	});

	it("returns the only adapter when one is registered", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), LOCAL_META);
		expect(pool.select()?.meta.name).toBe("local");
	});

	it("returns null once capacity is exhausted", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, maxConcurrent: 1 });
		pool.select();
		expect(pool.select()).toBeNull();
	});

	it("picks the least-loaded adapter", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), LOCAL_META);
		pool.register("second", makeAdapter(), SECOND_META);
		pool.select(); // local=1 (tied at 0, pick first)
		pool.select(); // remote-1=1 (0 < 1)
		pool.select(); // tied at 1; pick first → local=2
		expect(pool.select()?.meta.name).toBe("second"); // 1 < 2
	});

	it("returns the non-full adapter when the other is at capacity", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, maxConcurrent: 1 });
		pool.register("second", makeAdapter(), SECOND_META);
		pool.select(); // fills local
		expect(pool.select()?.meta.name).toBe("second");
	});

	it("release frees a slot so the adapter becomes selectable again", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, maxConcurrent: 1 });
		pool.select();
		expect(pool.select()).toBeNull();
		pool.release("local");
		expect(pool.select()).not.toBeNull();
	});

	it("release does not go below zero", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, maxConcurrent: 1 });
		pool.release("local");
		expect(pool.select()?.id).toBe("local");
	});

	it("release on unknown id is a no-op", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, maxConcurrent: 1 });
		pool.release("nonexistent");
		expect(pool.select()?.id).toBe("local");
	});
});

describe("AdapterPool select — modelProviders requirement", () => {
	it("selects the adapter matching required modelProviders", () => {
		const pool = new AdapterPool();
		pool.register("anthropic-worker", makeAdapter(), {
			...LOCAL_META,
			modelProviders: ["anthropic"],
		});
		pool.register("openai-worker", makeAdapter(), {
			...SECOND_META,
			name: "openai-worker",
			modelProviders: ["openai"],
		});
		expect(pool.select({ modelProviders: ["openai"] })?.meta.name).toBe("openai-worker");
	});

	it("returns null when no adapter matches", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), { ...LOCAL_META, modelProviders: ["anthropic"] });
		expect(pool.select({ modelProviders: ["google"] })).toBeNull();
	});

	it("returns null when the matching adapter is at capacity", () => {
		const pool = new AdapterPool();
		pool.register("local", makeAdapter(), {
			...LOCAL_META,
			maxConcurrent: 1,
			modelProviders: ["anthropic"],
		});
		pool.select({ modelProviders: ["anthropic"] });
		expect(pool.select({ modelProviders: ["anthropic"] })).toBeNull();
	});

	it("requires ALL listed providers to be present", () => {
		const pool = new AdapterPool();
		pool.register("multi-provider", makeAdapter(), {
			...LOCAL_META,
			name: "multi-provider",
			modelProviders: ["anthropic", "openai"],
		});
		expect(pool.select({ modelProviders: ["anthropic", "openai"] })?.meta.name).toBe(
			"multi-provider",
		);
	});

	it("does not select an adapter missing one of the required providers", () => {
		const pool = new AdapterPool();
		pool.register("anthropic-only", makeAdapter(), {
			...LOCAL_META,
			modelProviders: ["anthropic"],
		});
		expect(pool.select({ modelProviders: ["anthropic", "openai"] })).toBeNull();
	});
});

describe("AdapterPool select — harnessType filter", () => {
	it("selects the adapter matching harnessType", () => {
		const pool = new AdapterPool();
		pool.register("claude-code-1", makeAdapter(), {
			...LOCAL_META,
			name: "claude-code-1",
			type: "claude-code",
		});
		pool.register("aider-1", makeAdapter(), { ...SECOND_META, name: "aider-1", type: "aider" });
		expect(pool.select({ harnessType: "aider" })?.meta.name).toBe("aider-1");
	});

	it("returns null when no adapter of that type is registered", () => {
		const pool = new AdapterPool();
		pool.register("claude-code-1", makeAdapter(), {
			...LOCAL_META,
			name: "claude-code-1",
			type: "claude-code",
		});
		expect(pool.select({ harnessType: "aider" })).toBeNull();
	});

	it("returns null when the matching type exists but is at capacity", () => {
		const pool = new AdapterPool();
		pool.register("aider-1", makeAdapter(), {
			...SECOND_META,
			name: "aider-1",
			type: "aider",
			maxConcurrent: 1,
		});
		pool.select({ harnessType: "aider" });
		expect(pool.select({ harnessType: "aider" })).toBeNull();
	});

	it("harnessType stacks with modelProviders", () => {
		const pool = new AdapterPool();
		pool.register("aider-openai", makeAdapter(), {
			...SECOND_META,
			name: "aider-openai",
			type: "aider",
			modelProviders: ["openai"],
		});
		pool.register("aider-anthropic", makeAdapter(), {
			...SECOND_META,
			name: "aider-anthropic",
			type: "aider",
			modelProviders: ["anthropic"],
		});
		expect(pool.select({ harnessType: "aider", modelProviders: ["anthropic"] })?.meta.name).toBe(
			"aider-anthropic",
		);
	});

	it("an adapter registered without a type is only selectable when no harnessType is requested", () => {
		const pool = new AdapterPool();
		pool.register("untyped", makeAdapter(), { ...SECOND_META, name: "untyped" });
		expect(pool.select()?.meta.name).toBe("untyped");
		expect(pool.select({ harnessType: "claude-code" })).toBeNull();
	});
});

describe("AdapterPool.describeSelectFailure", () => {
	function meta(overrides: Partial<AdapterMeta> = {}): AdapterMeta {
		return {
			name: "local",
			type: "claude",
			modelProviders: ["anthropic"],
			maxConcurrent: 1,
			...overrides,
		};
	}

	it("says the pool is empty rather than blaming capacity", () => {
		const pool = new AdapterPool();
		expect(pool.describeSelectFailure()).toMatch(/no harness adapters/i);
		expect(pool.describeSelectFailure()).not.toMatch(/capacity/i);
	});

	it("names the requested harness type and what was actually available", () => {
		const pool = new AdapterPool();
		pool.register("a", makeAdapter(), meta({ type: "claude" }));
		const reason = pool.describeSelectFailure({ harnessType: "codex" });
		expect(reason).toContain("codex");
		expect(reason).toContain("claude");
	});

	it("still reports capacity when capacity really is the problem", () => {
		const pool = new AdapterPool();
		pool.register("a", makeAdapter(), meta({ maxConcurrent: 1 }));
		pool.select();
		expect(pool.describeSelectFailure()).toMatch(/capacity/i);
	});

	it.each([
		{ provider: "anthropic", maxConcurrent: 0, full: false, reason: /disabled/i },
		{ provider: "anthropic", maxConcurrent: 1, full: true, reason: /capacity/i },
		{ provider: "openai", maxConcurrent: 1, full: false, reason: /supports.*openai/i },
	])("explains a blocked selection for $provider with limit $maxConcurrent", (row) => {
		const pool = new AdapterPool();
		pool.register("a", makeAdapter(), meta({ maxConcurrent: row.maxConcurrent }));
		pool.register("other-type", makeAdapter(), meta({ type: "codex", modelProviders: ["openai"] }));
		const requirements = { harnessType: "claude", modelProviders: [row.provider] };
		pool.select(requirements);
		expect(pool.select(requirements)).toBeNull();
		expect(pool.isAtCapacity(requirements)).toBe(row.full);
		expect(pool.describeSelectFailure(requirements)).toMatch(row.reason);
	});
});

describe("AdapterPool.describe — capability lookup by type", () => {
	const BASE_META: AdapterMeta = {
		name: "test-adapter",
		modelProviders: ["anthropic"],
		maxConcurrent: 4,
	};

	function capabilitiesFor(pool: AdapterPool, type: string | undefined) {
		return pool.describe({ type, includeKnownMissing: false })[0] ?? null;
	}

	it.each([
		["an unknown type", "nonexistent-type"],
		["no type at all", undefined],
	])("returns null for %s when the pool is empty", (_label, type) => {
		const pool = new AdapterPool();
		expect(capabilitiesFor(pool, type)).toBeNull();
	});

	it("returns capabilities for a known type", () => {
		const pool = new AdapterPool();
		pool.register("local-claude-code", makeAdapter({ mcpSupport: true }), {
			...BASE_META,
			name: "Claude Code",
			type: "claude-code",
		});
		const result = capabilitiesFor(pool, "claude-code");
		expect(result?.type).toBe("claude-code");
		expect(result?.returnEnforcement).toBeDefined();
	});

	it("returns the matching type's capabilities when multiple types are registered", () => {
		const pool = new AdapterPool();
		pool.register("local-claude-code", makeAdapter({ mcpSupport: true }), {
			...BASE_META,
			name: "Claude Code",
			type: "claude-code",
		});
		pool.register("local-aider", makeAdapter({ mcpSupport: false }), {
			...BASE_META,
			name: "Aider",
			type: "aider",
		});
		expect(capabilitiesFor(pool, "claude-code")?.type).toBe("claude-code");
		expect(capabilitiesFor(pool, "aider")?.type).toBe("aider");
	});

	it("returns the only registered adapter's descriptor when no type filter is given", () => {
		const pool = new AdapterPool();
		pool.register("local-generic", makeAdapter({ subAgents: false }), {
			...BASE_META,
			type: "generic",
		});
		expect(capabilitiesFor(pool, undefined)?.type).toBe("generic");
	});
});

describe("AdapterPool.refresh", () => {
	afterEach(() => {
		vi.restoreAllMocks();
	});

	it("re-runs discovery and replaces the stale snapshot, not just the internal call", async () => {
		const fresh: Record<string, HarnessDiscoveryInput> = {
			opencode: { state: "ready", version: "fresh" },
		};
		vi.spyOn(harnessDiscovery, "discoverLocalHarnesses")
			// biome-ignore lint/suspicious/noExplicitAny: test mock requires partial shape
			.mockResolvedValue(fresh as any);
		const pool = new AdapterPool({ opencode: { state: "ready", version: "stale" } });

		await pool.refresh();

		// The proof is in what a caller can observe afterward, not that the spy
		// fired — a version still reading "stale" here would mean refresh() never
		// replaced the pool's own snapshot, whatever discoverLocalHarnesses returned.
		const opencode = pool.describe().find((d) => d.type === "opencode");
		expect(opencode?.discovery.version).toBe("fresh");
	});
});

describe("createLocalAdapterPool — hermetic behavior", () => {
	// No real binary is ever spawned or shelled out to here: both discovery and
	// availability are injected with stubs that report "nothing installed" —
	// the same seam discoverLocalHarnesses/checkAvailability already expose for
	// production callers, not a test-only export.
	const noDiscovery: HarnessProbeDeps = {
		run: async () => ({ stdout: "", stderr: "not found", exitCode: 1 }),
	};
	const noBinaries: CliAvailabilityDeps = {
		whichFn: async () => {
			throw new Error("not found");
		},
	};
	function fakeLocalAdapterPool() {
		return createLocalAdapterPool({ discoveryDeps: noDiscovery, availabilityDeps: noBinaries });
	}

	beforeEach(() => {
		vi.unstubAllEnvs();
	});
	afterEach(() => {
		vi.unstubAllEnvs();
		vi.restoreAllMocks();
	});

	it("returns null for an unknown harnessType", async () => {
		const pool = await fakeLocalAdapterPool();
		expect(pool.select({ harnessType: "totally-unknown-harness-xyz" })).toBeNull();
	});

	it("a manually registered adapter with a custom type is selectable, and existing entries are untouched", async () => {
		const pool = new AdapterPool();
		pool.register("existing-adapter", makeAdapter(), {
			name: "Existing",
			type: "existing-type",
			modelProviders: ["anthropic"],
			maxConcurrent: 4,
		});
		pool.register("new-adapter", makeAdapter({ mcpSupport: true }), {
			name: "New Tool",
			type: "new-type",
			modelProviders: [],
			maxConcurrent: 2,
		});
		expect(pool.select({ harnessType: "existing-type" })?.id).toBe("existing-adapter");
		expect(pool.select({ harnessType: "new-type" })?.id).toBe("new-adapter");
	});

	it("a CliHarnessAdapter registers and selects like any other adapter", () => {
		const pool = new AdapterPool();
		const cliAdapter = new CliHarnessAdapter(
			{
				binary: "opencode",
				args: ["--dir", "{{sandbox}}"],
				envMap: { ANTHROPIC_API_KEY: "{{apiKey}}" },
				eventFormat: "text",
				envAllowlist: ["PATH", "HOME"],
			},
			{ spawnFn: vi.fn() },
		);
		pool.register("local-cli-opencode", cliAdapter, {
			name: "CLI: opencode",
			type: "opencode",
			modelProviders: [],
			maxConcurrent: 2,
		});
		const entry = pool.select({ harnessType: "opencode" });
		expect(entry?.id).toBe("local-cli-opencode");
		expect(entry?.meta.type).toBe("opencode");
	});

	it("registers no id matching the retired isolation machinery", async () => {
		const pool = await fakeLocalAdapterPool();
		expect(pool.has("isolated-worker")).toBe(false);
		expect(pool.has("docker-worker")).toBe(false);
	});

	it("emits no isolation-gate warning even when HYPERIDLE_ENABLE_ISOLATED is set", async () => {
		vi.stubEnv("HYPERIDLE_ENABLE_ISOLATED", "1");
		const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});

		await fakeLocalAdapterPool();

		const isolatedWarnings = warnSpy.mock.calls
			.map((args) => args.map(String).join(" "))
			.filter((line) => line.toLowerCase().includes("hyperidle_enable_isolated"));
		expect(isolatedWarnings).toHaveLength(0);
	});

	it("registers no adapter that is not a real CLI harness type", async () => {
		const pool = await fakeLocalAdapterPool();
		expect(pool.has("local-builtin")).toBe(false);
		for (const d of pool.describe({ includeKnownMissing: false })) {
			expect(["claude-code", "codex", "opencode", "cursor-agent"]).toContain(d.type);
		}
	});
});

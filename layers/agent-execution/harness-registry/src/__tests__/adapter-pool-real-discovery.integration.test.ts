/**
 * Adapter-pool assertions that depend on a REAL harness binary being on PATH.
 */
import { describe, expect, test } from "vitest";
import { createLocalAdapterPool } from "../adapter-pool.js";
import { requireHarness } from "./require-harness.js";

describe("[harness:claude] createLocalAdapterPool — real PATH discovery", () => {
	requireHarness("claude");

	test("selects the registered local Claude adapter", async () => {
		const pool = await createLocalAdapterPool();
		expect(pool.select({ harnessType: "claude-code" })).toMatchObject({
			id: "local-claude-code",
			meta: { type: "claude-code" },
		});
	});

	test("registers no adapter that is not a real CLI harness", async () => {
		const pool = await createLocalAdapterPool();
		expect(pool.has("local-builtin")).toBe(false);
		for (const d of pool.describe({ includeKnownMissing: false })) {
			expect(["claude-code", "codex"]).toContain(d.type);
		}
	});
});

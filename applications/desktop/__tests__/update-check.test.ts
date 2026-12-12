/**
 * Unit tests for the update-check module.
 *
 * Tests the pure helpers (version comparison, throttle decision, URL selection)
 * and the full checkForUpdate path using an injected fake fetch.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	CHECK_INTERVAL_MS,
	checkForUpdate,
	type GitHubAsset,
	isNewer,
	parseVersion,
	pickDownloadUrl,
	RELEASES_URL,
	shouldCheck,
	type UpdateCheckState,
} from "../src/update-check/index.js";

// ---------------------------------------------------------------------------
// parseVersion
// ---------------------------------------------------------------------------

describe("parseVersion", () => {
	it("parses a plain release", () => {
		expect(parseVersion("1.2.3")).toEqual([1, 2, 3, ""]);
	});
	it("strips a leading v", () => {
		expect(parseVersion("v0.5.0")).toEqual([0, 5, 0, ""]);
	});
	it("parses a pre-release", () => {
		expect(parseVersion("v1.0.0-rc.7")).toEqual([1, 0, 0, "rc.7"]);
	});
	it("handles zeros", () => {
		expect(parseVersion("0.0.1")).toEqual([0, 0, 1, ""]);
	});
});

// ---------------------------------------------------------------------------
// isNewer
// ---------------------------------------------------------------------------

describe("isNewer", () => {
	// Minor bump
	it("1.1.0 > 1.0.0", () => expect(isNewer("1.0.0", "1.1.0")).toBe(true));
	it("1.0.0 is NOT newer than 1.1.0", () => expect(isNewer("1.1.0", "1.0.0")).toBe(false));

	// Same version
	it("equal versions → false", () => expect(isNewer("1.0.0", "1.0.0")).toBe(false));
	it("equal pre-releases → false", () => expect(isNewer("1.0.0-rc.7", "1.0.0-rc.7")).toBe(false));

	// Pre-release vs release (same major.minor.patch)
	it("1.0.0 > 1.0.0-rc.7 (release is newer than its own rc)", () =>
		expect(isNewer("1.0.0-rc.7", "1.0.0")).toBe(true));
	it("1.0.0-rc.7 is NOT newer than 1.0.0", () =>
		expect(isNewer("1.0.0", "1.0.0-rc.7")).toBe(false));

	// Pre-release progression
	it("1.0.0-rc.8 > 1.0.0-rc.7", () => expect(isNewer("1.0.0-rc.7", "1.0.0-rc.8")).toBe(true));
	it("1.0.0-rc.7 is NOT newer than 1.0.0-rc.8", () =>
		expect(isNewer("1.0.0-rc.8", "1.0.0-rc.7")).toBe(false));
	it("orders release candidate numbers numerically", () =>
		expect(isNewer("1.0.0-rc.9", "1.0.0-rc.10")).toBe(true));
	it("ignores tags outside the desktop release format", () =>
		expect(isNewer("1.0.0", "v2.0.0-test.1")).toBe(false));

	// A newer major makes the pre-release irrelevant
	it("2.0.0-rc.1 > 1.9.9", () => expect(isNewer("1.9.9", "2.0.0-rc.1")).toBe(true));

	// Pre-release vs an older release
	it("1.0.0-rc.1 > 0.9.9", () => expect(isNewer("0.9.9", "1.0.0-rc.1")).toBe(true));

	// Works with leading v
	it("handles leading v on candidate", () => expect(isNewer("1.0.0-rc.7", "v1.0.0")).toBe(true));
	it("handles leading v on current", () => expect(isNewer("v1.0.0", "1.0.0")).toBe(false));
});

// ---------------------------------------------------------------------------
// shouldCheck
// ---------------------------------------------------------------------------

describe("shouldCheck", () => {
	it("returns true when never checked (lastCheckedAt=0)", () => {
		const state: UpdateCheckState = { lastCheckedAt: 0 };
		expect(shouldCheck(state, Date.now())).toBe(true);
	});

	it("returns false when checked less than CHECK_INTERVAL_MS ago", () => {
		const now = Date.now();
		const state: UpdateCheckState = { lastCheckedAt: now - CHECK_INTERVAL_MS + 1000 };
		expect(shouldCheck(state, now)).toBe(false);
	});

	it("returns true when exactly CHECK_INTERVAL_MS has passed", () => {
		const now = Date.now();
		const state: UpdateCheckState = { lastCheckedAt: now - CHECK_INTERVAL_MS };
		expect(shouldCheck(state, now)).toBe(true);
	});

	it("returns true when more than CHECK_INTERVAL_MS has passed", () => {
		const now = Date.now();
		const state: UpdateCheckState = { lastCheckedAt: now - CHECK_INTERVAL_MS - 1 };
		expect(shouldCheck(state, now)).toBe(true);
	});
});

// ---------------------------------------------------------------------------
// pickDownloadUrl
// ---------------------------------------------------------------------------

function asset(name: string): GitHubAsset {
	return { name, browser_download_url: `https://example.com/${name}` };
}

describe("pickDownloadUrl", () => {
	it("picks the arm64 DMG when arch is arm64", () => {
		const assets: GitHubAsset[] = [
			asset("HyperIdle-1.0.0-x64.dmg"),
			asset("HyperIdle-1.0.0-arm64.dmg"),
		];
		expect(pickDownloadUrl(assets, "arm64")).toBe("https://example.com/HyperIdle-1.0.0-arm64.dmg");
	});

	it("picks the x64 DMG when arch is x64", () => {
		const assets: GitHubAsset[] = [
			asset("HyperIdle-1.0.0-arm64.dmg"),
			asset("HyperIdle-1.0.0-x64.dmg"),
		];
		expect(pickDownloadUrl(assets, "x64")).toBe("https://example.com/HyperIdle-1.0.0-x64.dmg");
	});

	it("does not choose an Apple Silicon installer for an Intel Mac", () => {
		const assets: GitHubAsset[] = [asset("HyperIdle-1.0.0-arm64.dmg")];
		expect(pickDownloadUrl(assets, "x64")).toBeUndefined();
	});

	it("returns undefined when there are no DMG assets", () => {
		const assets: GitHubAsset[] = [asset("HyperIdle-1.0.0.zip")];
		expect(pickDownloadUrl(assets, "arm64")).toBeUndefined();
	});

	it("returns undefined for an empty asset list", () => {
		expect(pickDownloadUrl([], "arm64")).toBeUndefined();
	});
});

// ---------------------------------------------------------------------------
// checkForUpdate — full path with fake fetch
// ---------------------------------------------------------------------------

/** Minimal fixture that mirrors the GitHub releases API response shape. */
function makeRelease(
	tag: string,
	prerelease = false,
	assetNames: string[] = [],
): {
	tag_name: string;
	prerelease: boolean;
	html_url: string;
	assets: GitHubAsset[];
} {
	return {
		tag_name: tag,
		prerelease,
		html_url: `https://github.com/idle-builders/hyperidle/releases/tag/${tag}`,
		assets: assetNames.map(asset),
	};
}

let tmpDir: string;

beforeEach(() => {
	tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-updatecheck-"));
});

afterEach(() => {
	fs.rmSync(tmpDir, { recursive: true, force: true });
	vi.restoreAllMocks();
});

describe("checkForUpdate", () => {
	it("returns null when the latest release is the same version as current", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([
					makeRelease("v1.0.0-rc.7", true, [`HyperIdle-1.0.0-rc.7-${process.arch}.dmg`]),
				]),
				{
					status: 200,
				},
			),
		);
		const result = await checkForUpdate("1.0.0-rc.7", tmpDir);
		expect(result).toBeNull();
	});

	it("returns null when the latest release is older than current", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([makeRelease("v0.9.0", false, [`HyperIdle-0.9.0-${process.arch}.dmg`])]),
				{
					status: 200,
				},
			),
		);
		const result = await checkForUpdate("1.0.0-rc.7", tmpDir);
		expect(result).toBeNull();
	});

	it("returns the update when a newer release exists", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([makeRelease("v1.0.0", false, [`HyperIdle-1.0.0-${process.arch}.dmg`])]),
				{
					status: 200,
				},
			),
		);
		const result = await checkForUpdate("1.0.0-rc.7", tmpDir);
		expect(result).not.toBeNull();
		expect(result?.version).toBe("1.0.0");
		expect(result?.downloadUrl).toContain(`HyperIdle-1.0.0-${process.arch}.dmg`);
	});

	it("returns the update when a newer pre-release exists beyond current release", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([
					makeRelease("v2.0.0-rc.1", true, [`HyperIdle-2.0.0-rc.1-${process.arch}.dmg`]),
				]),
				{ status: 200 },
			),
		);
		const result = await checkForUpdate("1.0.0", tmpDir);
		expect(result).not.toBeNull();
		expect(result?.version).toBe("2.0.0-rc.1");
	});

	it("finds the highest installable version even when releases arrive out of order", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([
					makeRelease("v1.2.0", false),
					makeRelease("v1.1.0-rc.9", true, [`HyperIdle-1.1.0-rc.9-${process.arch}.dmg`]),
					makeRelease("v1.1.0-rc.10", true, [`HyperIdle-1.1.0-rc.10-${process.arch}.dmg`]),
				]),
			),
		);
		expect(await checkForUpdate("1.0.0", tmpDir)).toEqual({
			version: "1.1.0-rc.10",
			downloadUrl: `https://example.com/HyperIdle-1.1.0-rc.10-${process.arch}.dmg`,
		});
	});

	it("checks again when the saved timestamp is invalid", async () => {
		fs.writeFileSync(path.join(tmpDir, "update-check.json"), "null");
		const name = `HyperIdle-1.1.0-${process.arch}.dmg`;
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(JSON.stringify([makeRelease("v1.1.0", false, [name])])),
		);
		expect(await checkForUpdate("1.0.0", tmpDir)).toEqual({
			version: "1.1.0",
			downloadUrl: `https://example.com/${name}`,
		});
	});

	it("returns null and does not throw on a network error", async () => {
		vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("offline"));
		const result = await checkForUpdate("1.0.0", tmpDir);
		expect(result).toBeNull();
	});

	it("returns null on a non-200 response", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response("rate limited", { status: 403 }));
		const result = await checkForUpdate("1.0.0", tmpDir);
		expect(result).toBeNull();
	});

	it("throttles: returns null on the second call within the interval", async () => {
		const fetchSpy = vi
			.spyOn(globalThis, "fetch")
			.mockResolvedValue(
				new Response(
					JSON.stringify([makeRelease("v1.1.0", false, [`HyperIdle-1.1.0-${process.arch}.dmg`])]),
					{ status: 200 },
				),
			);
		// First call: hits the network, finds update.
		const r1 = await checkForUpdate("1.0.0", tmpDir);
		expect(r1?.version).toBe("1.1.0");
		// Second call within the same hour: throttled.
		const r2 = await checkForUpdate("1.0.0", tmpDir);
		expect(r2).toBeNull();
		// fetch should have been called exactly once.
		expect(fetchSpy).toHaveBeenCalledTimes(1);
		expect(fetchSpy).toHaveBeenCalledWith(RELEASES_URL, expect.any(Object));
	});

	it("re-checks after the interval has elapsed (simulated by backdating the state file)", async () => {
		vi.spyOn(globalThis, "fetch").mockResolvedValue(
			new Response(
				JSON.stringify([makeRelease("v1.1.0", false, [`HyperIdle-1.1.0-${process.arch}.dmg`])]),
				{
					status: 200,
				},
			),
		);
		// Write a state file stamped 25 hours ago.
		const stateFile = path.join(tmpDir, "update-check.json");
		const oldState: UpdateCheckState = { lastCheckedAt: Date.now() - CHECK_INTERVAL_MS - 1000 };
		fs.writeFileSync(stateFile, JSON.stringify(oldState));

		const result = await checkForUpdate("1.0.0", tmpDir);
		expect(result?.version).toBe("1.1.0");
	});
});

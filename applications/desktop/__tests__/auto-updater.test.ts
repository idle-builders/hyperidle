import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_UPDATE_INTERVAL_MS, startAutoUpdater } from "../src/auto-update.js";

// Keep autoUpdater as a ref so tests can inspect mutations startAutoUpdater makes.
const mocks = vi.hoisted(() => {
	const autoUpdater = {
		checkForUpdates: vi.fn(),
		on: vi.fn(),
		allowPrerelease: false,
		currentVersion: { prerelease: [] as (string | number)[] },
	};
	return { app: { isPackaged: false }, autoUpdater };
});

vi.mock("electron", () => ({ app: mocks.app }));
vi.mock("electron-updater", () => ({ default: { autoUpdater: mocks.autoUpdater } }));

beforeEach(() => {
	vi.useFakeTimers();
	mocks.app.isPackaged = true;
	mocks.autoUpdater.allowPrerelease = false;
	mocks.autoUpdater.currentVersion.prerelease = [];
	mocks.autoUpdater.checkForUpdates.mockReset();
	mocks.autoUpdater.on.mockReset();
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllEnvs();
	vi.useRealTimers();
});

describe("startAutoUpdater", () => {
	it("skips update checks in development", async () => {
		mocks.app.isPackaged = false;
		await startAutoUpdater();
		expect(mocks.autoUpdater.checkForUpdates).not.toHaveBeenCalled();
	});

	it("checks for updates silently in a packaged app", async () => {
		mocks.autoUpdater.checkForUpdates.mockResolvedValue(null);
		await startAutoUpdater();
		expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledOnce();
	});

	it("re-checks periodically while running", async () => {
		mocks.autoUpdater.checkForUpdates.mockResolvedValue(null);

		await startAutoUpdater();
		expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledOnce();

		await vi.advanceTimersByTimeAsync(AUTO_UPDATE_INTERVAL_MS);
		expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(2);
	});

	it.each(["check", "download"] as const)("logs a failed %s", async (stage) => {
		const error = new Error("network unreachable");
		const write = vi.spyOn(process.stderr, "write").mockReturnValue(true);
		if (stage === "check") {
			mocks.autoUpdater.checkForUpdates.mockRejectedValue(error);
		} else {
			mocks.autoUpdater.checkForUpdates.mockImplementation(async () => ({
				downloadPromise: Promise.reject(error),
			}));
		}

		await startAutoUpdater();

		expect(write).toHaveBeenCalledWith(expect.stringContaining("network unreachable"));
	});

	it.each(["available", "older", "missing"] as const)(
		"selects an update for an RC install when stable is %s",
		async (stable) => {
			mocks.autoUpdater.allowPrerelease = true;
			mocks.autoUpdater.currentVersion.prerelease = ["rc", 7];
			const tracks: boolean[] = [];
			mocks.autoUpdater.checkForUpdates.mockImplementation(async () => {
				const prerelease = mocks.autoUpdater.allowPrerelease;
				tracks.push(prerelease);
				if (!prerelease && stable === "missing") {
					throw new Error("No stable release published");
				}
				return { isUpdateAvailable: prerelease || stable === "available" };
			});
			vi.spyOn(process.stderr, "write").mockReturnValue(true);

			await startAutoUpdater();
			await vi.advanceTimersByTimeAsync(AUTO_UPDATE_INTERVAL_MS);

			expect(tracks).toEqual(stable === "available" ? [false, false] : [false, true, false, true]);
		},
	);

	it("checks only stable from a stable install", async () => {
		const tracks: boolean[] = [];
		mocks.autoUpdater.checkForUpdates.mockImplementation(async () => {
			tracks.push(mocks.autoUpdater.allowPrerelease);
			return { isUpdateAvailable: false };
		});

		await startAutoUpdater();

		expect(tracks).toEqual([false]);
	});
});

describe("AUTO_UPDATE_INTERVAL_MS", () => {
	it.each([
		["1000", 3 * 60 * 1000],
		["300000", 300000],
		["2147483648", 4 * 60 * 60 * 1000],
		["Infinity", 4 * 60 * 60 * 1000],
	])("schedules the next check safely for an interval of %s", async (value, interval) => {
		vi.stubEnv("HYPERIDLE_UPDATE_INTERVAL_MS", value);
		vi.resetModules();
		const { startAutoUpdater: start } = await import("../src/auto-update.js");
		mocks.autoUpdater.checkForUpdates.mockResolvedValue(null);

		await start();
		await vi.advanceTimersByTimeAsync(interval - 1);
		expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledOnce();

		await vi.advanceTimersByTimeAsync(1);
		expect(mocks.autoUpdater.checkForUpdates).toHaveBeenCalledTimes(2);
	});
});

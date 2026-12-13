import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_UPDATE_INTERVAL_MS, startAutoUpdater } from "../src/auto-update.js";

const { app, checkForUpdates, on } = vi.hoisted(() => ({
	app: { isPackaged: false },
	checkForUpdates: vi.fn(),
	on: vi.fn(),
}));

vi.mock("electron", () => ({ app }));
vi.mock("electron-updater", () => ({ default: { autoUpdater: { checkForUpdates, on } } }));

beforeEach(() => {
	app.isPackaged = true;
	checkForUpdates.mockReset();
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.useRealTimers();
});

describe("startAutoUpdater", () => {
	it("skips update checks in development", async () => {
		app.isPackaged = false;
		await startAutoUpdater();
		expect(checkForUpdates).not.toHaveBeenCalled();
	});

	it("checks for updates silently in a packaged app", async () => {
		checkForUpdates.mockResolvedValue(null);
		await startAutoUpdater();
		expect(checkForUpdates).toHaveBeenCalledOnce();
	});

	it("re-checks periodically while running", async () => {
		vi.useFakeTimers();
		checkForUpdates.mockResolvedValue(null);

		await startAutoUpdater();
		expect(checkForUpdates).toHaveBeenCalledOnce();

		await vi.advanceTimersByTimeAsync(AUTO_UPDATE_INTERVAL_MS);
		expect(checkForUpdates).toHaveBeenCalledTimes(2);
	});

	it.each(["check", "download"] as const)("logs a failed %s", async (stage) => {
		const error = new Error("network unreachable");
		const write = vi.spyOn(process.stderr, "write").mockReturnValue(true);
		if (stage === "check") {
			checkForUpdates.mockRejectedValue(error);
		} else {
			checkForUpdates.mockImplementation(async () => ({
				downloadPromise: Promise.reject(error),
			}));
		}

		await startAutoUpdater();

		expect(write).toHaveBeenCalledWith(expect.stringContaining("network unreachable"));
	});
});

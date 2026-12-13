import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startAutoUpdater } from "../src/auto-update.js";

const { app, checkForUpdates } = vi.hoisted(() => ({
	app: { isPackaged: false },
	checkForUpdates: vi.fn(),
}));

vi.mock("electron", () => ({ app }));
vi.mock("electron-updater", () => ({ default: { autoUpdater: { checkForUpdates } } }));

beforeEach(() => {
	app.isPackaged = true;
	checkForUpdates.mockReset();
});

afterEach(() => {
	vi.restoreAllMocks();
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

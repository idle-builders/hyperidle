import { app } from "electron";
import updater from "electron-updater";

// @lore: 4-hour periodic check — menu-bar app stays running all day; daily is too coarse, hourly too aggressive on battery/network.
// @lore: HYPERIDLE_UPDATE_INTERVAL_MS — test-build override only; never set in production.
export const AUTO_UPDATE_INTERVAL_MS =
	Number(process.env.HYPERIDLE_UPDATE_INTERVAL_MS) || 4 * 60 * 60 * 1000;

async function checkOnce(): Promise<void> {
	try {
		const result = await updater.autoUpdater.checkForUpdates();
		await result?.downloadPromise;
	} catch (error) {
		process.stderr.write(`[desktop] auto-update failed: ${String(error)}\n`);
	}
}

export async function startAutoUpdater(): Promise<void> {
	if (!app.isPackaged) return;

	// @lore: register once so the events are logged without accumulating listeners across periodic checks.
	updater.autoUpdater.on("checking-for-update", () => {
		process.stderr.write("[desktop] auto-update: checking\n");
	});
	updater.autoUpdater.on("update-available", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: available ${info.version}\n`);
	});
	updater.autoUpdater.on("update-not-available", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: up-to-date (${info.version})\n`);
	});
	updater.autoUpdater.on("update-downloaded", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: downloaded ${info.version}, installs on quit\n`);
	});

	await checkOnce();
	setInterval(() => {
		void checkOnce();
	}, AUTO_UPDATE_INTERVAL_MS);
}

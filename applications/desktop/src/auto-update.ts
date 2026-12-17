import { app } from "electron";
import updater from "electron-updater";

const MIN_UPDATE_INTERVAL_MS = 3 * 60 * 1000;
const MAX_TIMER_DELAY_MS = 2_147_483_647;

// @lore: 4-hour periodic check — menu-bar app stays running all day; daily is too coarse, hourly too aggressive on battery/network.
const DEFAULT_UPDATE_INTERVAL_MS = 4 * 60 * 60 * 1000;
const requestedInterval =
	Number(process.env.HYPERIDLE_UPDATE_INTERVAL_MS) || DEFAULT_UPDATE_INTERVAL_MS;
// @lore: Node timer overflow — delays above the signed 32-bit limit become 1 ms.
export const AUTO_UPDATE_INTERVAL_MS =
	requestedInterval > MAX_TIMER_DELAY_MS
		? DEFAULT_UPDATE_INTERVAL_MS
		: Math.max(MIN_UPDATE_INTERVAL_MS, requestedInterval);

async function checkForRelease(allowPrerelease: boolean) {
	const { autoUpdater } = updater;
	autoUpdater.allowPrerelease = allowPrerelease;
	try {
		return await autoUpdater.checkForUpdates();
	} catch (error) {
		process.stderr.write(`[desktop] auto-update failed: ${String(error)}\n`);
		return null;
	}
}

export async function startAutoUpdater(): Promise<void> {
	if (!app.isPackaged) return;

	const { autoUpdater } = updater;
	const installedPrerelease = autoUpdater.currentVersion.prerelease.length > 0;

	// @lore: register once so the events are logged without accumulating listeners across periodic checks.
	autoUpdater.on("checking-for-update", () => {
		process.stderr.write("[desktop] auto-update: checking\n");
	});
	autoUpdater.on("update-available", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: available ${info.version}\n`);
	});
	autoUpdater.on("update-not-available", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: up-to-date (${info.version})\n`);
	});
	autoUpdater.on("update-downloaded", (info: { version: string }) => {
		process.stderr.write(`[desktop] auto-update: downloaded ${info.version}, installs on quit\n`);
	});

	async function checkAndSchedule(): Promise<void> {
		// @lore: GitHub updater — prerelease lookup for an RC only sees RC tags, so check Latest first.
		const stable = await checkForRelease(false);
		const result =
			installedPrerelease && !stable?.isUpdateAvailable ? await checkForRelease(true) : stable;
		try {
			await result?.downloadPromise;
		} catch (error) {
			process.stderr.write(`[desktop] auto-update failed: ${String(error)}\n`);
		}
		setTimeout(() => {
			void checkAndSchedule();
		}, AUTO_UPDATE_INTERVAL_MS);
	}

	await checkAndSchedule();
}

import { app } from "electron";
import updater from "electron-updater";

export async function startAutoUpdater(): Promise<void> {
	if (!app.isPackaged) return;

	try {
		// @lore: Electron Updater enables the rc channel from the installed version's prerelease tag.
		const result = await updater.autoUpdater.checkForUpdates();
		await result?.downloadPromise;
	} catch (error) {
		process.stderr.write(`[desktop] auto-update failed: ${String(error)}\n`);
	}
}

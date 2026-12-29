// Starts the browser and other programs so that a comparison leaves nothing behind, even when it is killed.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as os from "node:os";
import * as path from "node:path";

const wrapper = path.join(import.meta.dirname, "watched.sh");
const env = (base = process.env) => ({ ...base, PARITY_PARENT: String(process.pid) });

export function runWatched(program, args, options = {}) {
	return execFileSync(wrapper, [program, ...args], { ...options, detached: true, env: env(options.env) });
}

export function startWatched(program, args, options = {}) {
	return spawn(wrapper, [program, ...args], { ...options, detached: true, env: env(options.env) });
}

export function temporaryFolder(prefix) {
	if (!prefix || !path.isAbsolute(prefix)) throw new Error("Expected an absolute temporary folder prefix");
	const folder = fs.mkdtempSync(prefix);
	watchFolder(folder, "remove");
	return folder;
}

export function watchPictures(folder) {
	watchFolder(folder, String(process.pid));
}

// The pipe closes even on SIGKILL. A new run can already own the same path by then.
function watchFolder(folder, mode, lock = "") {
	const args = [path.join(import.meta.dirname, "cleanup.mjs"), folder, String(fs.statSync(folder).ino), mode, lock];
	const child = spawn(process.execPath, args, { detached: true, stdio: ["pipe", "ignore", "ignore"] });
	child.stdin.unref();
	child.unref();
	return child;
}

let requested = false;

/**
 * Playwright's own headless browser, never the installed Chrome. Only one runs on this computer:
 * another script waits here until it is closed. Use pages or contexts of the one you have.
 */
export async function launch(old, options = {}) {
	const { chromium } = createRequire(path.join(old, "package.json"))("@playwright/test");
	const turn = path.join(os.tmpdir(), "hyperidle-parity-browser.pid");
	if (requested) throw new Error("This script already requested a browser: open another page in it");
	requested = true;
	// The watcher stays alive until it has released the lock, even if this script dies.
	const folder = fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-browser-"));
	const watcher = watchFolder(folder, "remove", turn);
	const free = () => {
		requested = false;
		watcher.stdin.end();
	};
	try {
		// shlock takes over from a script that is gone.
		for (let waits = 0; ; waits++) {
			const lock = spawnSync("shlock", ["-p", String(watcher.pid), "-f", turn]);
			if (lock.error) throw lock.error;
			if (lock.status === 0) break;
			// Keep random-editor's two-minute stall watch from killing a waiting recorder.
			if (waits % 60 === 0) console.error("Waiting for the browser of another run");
			await new Promise((done) => setTimeout(done, 1000));
		}
		// The browser's profile and downloads go in a folder that is removed also when this script
		// is killed hard. The browser reads the folder for them from TMPDIR.
		const usual = process.env.TMPDIR;
		process.env.TMPDIR = folder;
		// Without its handlers a signal ends the script, and the browser goes with it.
		const browser = await chromium.launch({
			handleSIGINT: false,
			handleSIGTERM: false,
			handleSIGHUP: false,
			...options,
		}).finally(() => {
			if (usual === undefined) delete process.env.TMPDIR;
			else process.env.TMPDIR = usual;
		});
		if (!browser.isConnected()) throw new Error("Browser disconnected during launch");
		browser.once("disconnected", free);
		return browser;
	} catch (error) {
		free();
		throw error;
	}
}

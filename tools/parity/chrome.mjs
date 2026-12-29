// Starts Chrome and other programs so that a comparison leaves nothing behind, even when it is killed.
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import { createRequire } from "node:module";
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
function watchFolder(folder, mode) {
	const args = [path.join(import.meta.dirname, "cleanup.mjs"), folder, String(fs.statSync(folder).ino), mode];
	const child = spawn(process.execPath, args, { detached: true, stdio: ["pipe", "ignore", "ignore"] });
	child.stdin.unref();
	child.unref();
}

export async function launch(old, { off = [], args = [], ...options } = {}) {
	const { chromium } = createRequire(path.join(old, "package.json"))("@playwright/test");
	return chromium.launch({
		channel: "chrome",
		// Playwright swallows HUP while other handles (Vite, the old server) keep Node alive.
		handleSIGINT: false,
		handleSIGTERM: false,
		handleSIGHUP: false,
		...options,
		executablePath: wrapper,
		env: env(options.env),
		args: off.length ? [...args, `--disable-features=${off.join(",")}`] : args,
	});
}

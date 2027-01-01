import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { setTimeout as wait } from "node:timers/promises";

/** Stops a database left running in any profile of this folder, while `ours` says it is still ours. */
export async function stopOrphanPostgres(folder, ours = () => true) {
	for (const entry of fs.readdirSync(folder)) {
		if (!ours()) return;
		await stopPostgres(path.join(folder, entry), ours);
	}
}

// PostgreSQL has its own process group. A stale postmaster.pid alone cannot identify it.
export async function stopPostgres(profile, ours = () => true) {
	const data = path.join(profile, "postgres");
	const file = path.join(data, "postmaster.pid");
	if (!fs.lstatSync(profile, { throwIfNoEntry: false })?.isDirectory() ||
		!fs.lstatSync(data, { throwIfNoEntry: false })?.isDirectory() ||
		!fs.lstatSync(file, { throwIfNoEntry: false })?.isFile()) return;
	try {
		const lines = fs.readFileSync(file, "utf8").split("\n");
		const pid = Number(lines[0]);
		const socket = lines[4];
		if (!Number.isInteger(pid) || pid <= 1 || lines[1] !== data) return;
		const owns = () => {
			const cwd = execFileSync("/usr/sbin/lsof", ["-a", "-p", String(pid), "-d", "cwd", "-c", "postgres", "-Fn"], { encoding: "utf8" });
			return cwd.split("\n").includes("n" + fs.realpathSync(data));
		};
		// Fast shutdown, then immediate: killed hard, PostgreSQL leaves its shared memory
		// segment behind, and macOS has only 32.
		for (const [signal, waits] of [["SIGINT", 300], ["SIGQUIT", 100], ["SIGKILL", 0]]) {
			if (!fs.existsSync(file)) break;
			// The next run may have replaced postmaster.pid since we chose this profile.
			if (!owns() || !ours()) return;
			process.kill(pid, signal);
			for (let i = 0; i < waits && fs.existsSync(file); i++) await wait(100);
		}
		if (/^\/tmp\/hi-pg-[a-zA-Z0-9]+$/.test(socket)) fs.rmdirSync(socket);
	} catch {}
}

if (import.meta.main) {
	const [, , folder, inode, mode, lock] = process.argv;
	for await (const _ of process.stdin) {}
	// Let the host shut down its database before checking for a stranded one.
	await wait(1000);
	if (lock) {
		try {
			if (fs.readFileSync(lock, "utf8").trim() === String(process.pid)) fs.unlinkSync(lock);
		} catch {}
	}
	// A waiting run can take over the folder at any moment.
	const ours = () => {
		if (String(fs.lstatSync(folder, { throwIfNoEntry: false })?.ino) !== inode) return false;
		if (mode === "remove") return true;
		try {
			return fs.readFileSync(path.join(folder, "pid"), "utf8").trim() === mode;
		} catch {
			return false;
		}
	};
	if (ours()) {
		await stopOrphanPostgres(folder, ours);
		if (mode === "remove" && String(fs.lstatSync(folder).ino) === inode) fs.rmSync(folder, { recursive: true });
	}
}

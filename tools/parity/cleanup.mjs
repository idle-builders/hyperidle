import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { setTimeout as wait } from "node:timers/promises";

// PostgreSQL has its own process group. A stale postmaster.pid alone cannot identify it.
export async function stopOrphanPostgres(folder) {
	for (const entry of fs.readdirSync(folder)) {
		const data = path.join(folder, entry, "postgres");
		const file = path.join(data, "postmaster.pid");
		if (!fs.existsSync(file)) continue;
		try {
			const lines = fs.readFileSync(file, "utf8").split("\n");
			const pid = Number(lines[0]);
			const socket = lines[4];
			if (!Number.isInteger(pid) || pid <= 1 || lines[1] !== data) continue;
			const owns = () => {
				const cwd = execFileSync("/usr/sbin/lsof", ["-a", "-p", String(pid), "-d", "cwd", "-c", "postgres", "-Fn"], { encoding: "utf8" });
				return cwd.split("\n").includes("n" + fs.realpathSync(data));
			};
			if (!owns()) continue;
			process.kill(pid, "SIGINT");
			for (let i = 0; i < 50 && fs.existsSync(file); i++) await wait(100);
			if (fs.existsSync(file) && owns()) process.kill(pid, "SIGKILL");
			if (/^\/tmp\/hi-pg-[a-zA-Z0-9]+$/.test(socket)) fs.rmdirSync(socket);
		} catch {}
	}
}

if (import.meta.main) {
	const [, , folder, inode, mode] = process.argv;
	for await (const _ of process.stdin) {}
	// Let the host shut down its database before checking for a stranded one.
	await wait(1000);
	if (String(fs.lstatSync(folder, { throwIfNoEntry: false })?.ino) === inode &&
		(mode === "remove" || fs.readFileSync(path.join(folder, "pid"), "utf8").trim() === mode)) {
		await stopOrphanPostgres(folder);
		if (mode === "remove" && String(fs.lstatSync(folder).ino) === inode) fs.rmSync(folder, { recursive: true });
	}
}

import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import { claimRunnerSocket, watchNativeParent } from "../native-lifetime.js";

const dirs: string[] = [];
function tempDir(prefix: string): string {
	const dir = mkdtempSync(join(tmpdir(), prefix));
	dirs.push(dir);
	return dir;
}

afterEach(() => {
	while (dirs.length) rmSync(dirs.pop()!, { recursive: true, force: true });
});

describe("native runner lifetime", () => {
	test("runner advertises its program states and releases a half-open connection", async () => {
		const dir = tempDir("hi-program-");
		const states = { codex: "ready", claude: "unauthenticated" };
		const server = await claimRunnerSocket(dir, new AbortController().signal, () => states);
		const client = createConnection({ path: join(dir, "runner.sock"), allowHalfOpen: true });
		try {
			const body = await new Promise<string>((resolve, reject) => {
				let data = "";
				client.on("data", (chunk) => {
					data += chunk;
				});
				client.once("end", () => resolve(data));
				client.once("error", reject);
			});
			await new Promise<void>((resolve) => server.close(() => resolve()));
			expect(body).toBe(JSON.stringify(states));
		} finally {
			client.destroy();
			server.close();
		}
	});
	test("claimRunnerSocket closes cleanly when programs callback throws", async () => {
		const dir = tempDir("hi-program-err-");
		const server = await claimRunnerSocket(dir, new AbortController().signal, () => {
			throw new Error("boom");
		});
		const client = createConnection({ path: join(dir, "runner.sock") });
		try {
			const body = await new Promise<string>((resolve) => {
				let data = "";
				client.on("data", (chunk) => (data += chunk));
				client.once("close", () => resolve(data));
			});
			expect(body).toBe("");
		} finally {
			client.destroy();
			await new Promise<void>((resolve) => server.close(() => resolve()));
		}
	});
	test("watchNativeParent rejects non-3 fd values", () => {
		expect(() => watchNativeParent("", () => undefined)).toThrow("HYPERIDLE_PARENT_FD must be 3");
		expect(() => watchNativeParent("4", () => undefined)).toThrow("HYPERIDLE_PARENT_FD must be 3");
	});

	test("runner-entry fails fast when HYPERIDLE_PARENT_FD=3 is set without inherited fd 3", () => {
		const dataDir = tempDir("hi-missing-fd-");
		const res = spawnSync(
			process.execPath,
			["--import", "tsx", join(import.meta.dirname, "../runner-entry.ts")],
			{
				stdio: ["ignore", "pipe", "pipe"],
				timeout: 10_000,
				env: {
					...process.env,
					HYPERIDLE_SERVER_URL: "http://127.0.0.1:1",
					HYPERIDLE_API_KEY: "test-key",
					HYPERIDLE_DATA_DIR: dataDir,
					HYPERIDLE_PARENT_FD: "3",
				},
			},
		);
		expect(res.status).toBe(1);
		expect(res.stderr.toString()).toContain("HYPERIDLE_PARENT_FD=3");
	});

	test("runner-entry exits cleanly on immediate parent pipe EOF without booting runner", async () => {
		const dataDir = tempDir("hi-eof-");
		const child = spawn(
			process.execPath,
			["--import", "tsx", join(import.meta.dirname, "../runner-entry.ts")],
			{
				stdio: ["ignore", "pipe", "pipe", "pipe"],
				env: {
					...process.env,
					HYPERIDLE_SERVER_URL: "http://127.0.0.1:1",
					HYPERIDLE_API_KEY: "test-key",
					HYPERIDLE_DATA_DIR: dataDir,
					HYPERIDLE_PARENT_FD: "3",
				},
			},
		);
		const parentPipe = child.stdio[3];
		if (parentPipe && "end" in parentPipe) parentPipe.end();
		const code = await new Promise<number | null>((resolve, reject) => {
			child.once("error", reject);
			child.once("close", (exitCode) => resolve(exitCode));
		});
		expect(code).toBe(0);
		expect(existsSync(join(dataDir, "runner.sock"))).toBe(false);
	});

	test("claimRunnerSocket waits for live owner to release and handles handoff cleanly", async () => {
		const dataDir = tempDir("hi-sock-");
		const first = await claimRunnerSocket(dataDir, new AbortController().signal);
		const ac = new AbortController();
		const secondPromise = claimRunnerSocket(dataDir, ac.signal);
		// Let the second caller observe EADDRINUSE while the first owner is live.
		await new Promise((r) => setTimeout(r, 150));
		await new Promise<void>((resolve) => first.close(() => resolve()));
		const second = await secondPromise;
		expect(second.listening).toBe(true);
		await new Promise<void>((resolve) => second.close(() => resolve()));
		expect(existsSync(join(dataDir, "runner.sock"))).toBe(false);
	});

	test("claimRunnerSocket recovers a stale socket and rejects non-socket files", async () => {
		const dataDir = tempDir("hi-stale-");
		const sockPath = join(dataDir, "runner.sock");
		// Create a non-socket file and verify refusal.
		writeFileSync(sockPath, "not-a-socket");
		await expect(claimRunnerSocket(dataDir, new AbortController().signal)).rejects.toThrow(
			"Expected a runner socket",
		);
		rmSync(sockPath);

		// Create a socket left behind by a crashed process by listening in a subprocess killed with SIGKILL.
		const holder = spawn(
			process.execPath,
			[
				"-e",
				`require("node:net").createServer().listen(${JSON.stringify(sockPath)}, () => process.stdout.write("ready"))`,
			],
			{ stdio: ["ignore", "pipe", "ignore"] },
		);
		await new Promise<void>((resolve) => holder.stdout.once("data", () => resolve()));
		holder.kill("SIGKILL");
		await new Promise<void>((resolve) => holder.once("close", () => resolve()));

		const recovered = await claimRunnerSocket(dataDir, new AbortController().signal);
		await new Promise<void>((resolve) => recovered.close(() => resolve()));
	});

	test("claimRunnerSocket aborts cleanly while waiting on a live owner", async () => {
		const dataDir = tempDir("hi-abort-");
		const sockPath = join(dataDir, "runner.sock");
		const blocker = createServer((c) => c.destroy());
		await new Promise<void>((resolve) => blocker.listen(sockPath, resolve));
		const ac = new AbortController();
		const pending = claimRunnerSocket(dataDir, ac.signal);
		setTimeout(() => ac.abort("parent EOF"), 50);
		await expect(pending).rejects.toMatchObject({ name: "AbortError", cause: "parent EOF" });
		await new Promise<void>((resolve) => blocker.close(() => resolve()));
	});
});

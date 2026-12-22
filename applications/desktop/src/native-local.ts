import { spawn, spawnSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import {
	chmodSync,
	closeSync,
	constants,
	fstatSync,
	lstatSync,
	mkdirSync,
	openSync,
	readdirSync,
	readFileSync,
	renameSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { createConnection, createServer as createSocketServer } from "node:net";
import { isAbsolute, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { applyFactoryCoreState } from "@hyperidle/core-api";
import { applyMigrations, createPgliteDb, isDowngrade } from "@hyperidle/db";
import { getPort, type ServerHandle, startServer } from "./boot-server.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));

function stat(path: string) {
	try {
		return lstatSync(path);
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
	}
}

function privateFile(path: string, initial: string): string {
	if (!stat(path)) writeFileSync(path, initial, { mode: 0o600, flag: "wx" });
	const info = lstatSync(path);
	if (!info.isFile() || info.nlink !== 1 || info.uid !== process.getuid?.() || info.mode & 0o077) {
		throw new Error("Expected a private profile file");
	}
	return readFileSync(path, "utf8").trim();
}

function formatError(error: unknown): string {
	if (error instanceof AggregateError) {
		const details = error.errors.map((entry) =>
			entry && typeof entry === "object" && "phase" in entry && "cause" in entry
				? `${String(entry.phase)}: ${formatError(entry.cause)}`
				: formatError(entry),
		);
		return `${error.message} (${details.join("; ")})`;
	}
	return error instanceof Error ? error.message : String(error);
}

async function waitDrain(label: string, work: Promise<void>) {
	process.stderr.write(`Waiting for ${label}\n`);
	const timer = setInterval(() => process.stderr.write(`Still waiting for ${label}\n`), 10_000);
	timer.unref();
	try {
		await work;
	} finally {
		clearInterval(timer);
	}
}

function socketIsLive(path: string): Promise<boolean> {
	const info = stat(path);
	if (!info) return Promise.resolve(false);
	if (!info.isSocket()) throw new Error("Expected a profile socket");
	return new Promise((resolve, reject) => {
		const probe = createConnection(path);
		probe.setTimeout(1000, () => probe.destroy(new Error("Profile socket probe timed out")));
		probe.once("connect", () => {
			probe.destroy();
			resolve(true);
		});
		probe.once("error", (error: NodeJS.ErrnoException) => {
			if (error.code === "ECONNREFUSED" || error.code === "ENOENT") resolve(false);
			else reject(error);
		});
	});
}

async function run() {
	const arg = process.argv[2];
	const createDemo = process.argv.length === 4 && process.argv[3] === "--demo";
	if (!(arg && isAbsolute(arg) && (process.argv.length === 3 || createDemo))) {
		throw new Error("Pass an absolute scratch profile path and optionally --demo");
	}
	const profile = resolve(arg);
	if (!stat(profile)) mkdirSync(profile, { mode: 0o700 });
	const info = lstatSync(profile);
	if (!info.isDirectory() || info.uid !== process.getuid?.()) throw new Error("Unsafe profile");
	const marker = join(profile, "workspace-id");
	const socketPath = join(profile, "host.sock");
	if (Buffer.byteLength(join(profile, "runner", "runner.sock")) >= 104)
		throw new Error("Profile path is too long for a Unix socket");
	const empty = readdirSync(profile).length === 0;
	if (createDemo && !empty) throw new Error("Demo setup requires an empty profile");
	if (!(empty || stat(marker)?.isFile())) {
		throw new Error("Refusing a nonempty directory without a workspace-id");
	}
	chmodSync(profile, 0o700);

	const lock = openSync(
		join(profile, "host.lock"),
		constants.O_CREAT | constants.O_RDWR | constants.O_NOFOLLOW | constants.O_NONBLOCK,
		0o600,
	);
	try {
		const info = fstatSync(lock);
		if (!info.isFile() || info.nlink !== 1 || info.uid !== process.getuid?.()) {
			throw new Error("Unsafe host lock");
		}
		// lockf locks the inherited open file description, which stays open in Node.
		const acquisition = spawnSync("/usr/bin/lockf", ["-s", "-t", "0", "3"], {
			stdio: ["ignore", "ignore", "inherit", lock],
		});
		if (acquisition.error) throw acquisition.error;
		if (acquisition.status === 75) throw new Error("Profile already has a host");
		if (acquisition.status !== 0) throw new Error("Could not lock the profile");
	} catch (error) {
		closeSync(lock);
		throw error;
	}

	const discovery = join(profile, "connection.json");
	const temporary = join(profile, `.connection-${randomUUID()}.json`);
	const owner = createSocketServer((socket) => socket.destroy());
	const stop = new AbortController();
	const requestStop = () => stop.abort();
	let server: ServerHandle | undefined;
	let runner: { pid: number | undefined; stop: () => void; drained: Promise<void> } | undefined;
	let restartRequested = true;
	let ownsSocket = false;

	function restartRunner() {
		if (!(runner || stop.signal.aborted)) restartRequested = true;
	}

	process.on("SIGINT", requestStop);
	process.on("SIGTERM", requestStop);
	process.on("SIGUSR2", restartRunner);
	try {
		const entries = readdirSync(profile).filter((name) => name !== "host.lock");
		if (createDemo && entries.length > 0) throw new Error("Demo setup requires an empty profile");
		if (entries.length > 0 && !stat(marker)?.isFile()) {
			throw new Error("Refusing a nonempty directory without a workspace-id");
		}
		const demoPath = join(profile, "demo");
		if (createDemo) writeFileSync(demoPath, "1", { mode: 0o600, flag: "wx" });
		const demo = Boolean(stat(demoPath));
		if (demo && privateFile(demoPath, "1") !== "1") throw new Error("Invalid demo marker");
		const workspaceId = privateFile(marker, randomUUID());
		if (!/^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i.test(workspaceId)) {
			throw new Error("Invalid workspace-id");
		}
		if (await socketIsLive(socketPath)) throw new Error("Profile already has a host");
		rmSync(discovery, { force: true });
		rmSync(socketPath, { force: true });
		await new Promise<void>((resolve, reject) => {
			owner.once("error", reject);
			owner.listen(socketPath, () => {
				owner.off("error", reject);
				owner.on("error", () => undefined);
				resolve();
			});
		});
		ownsSocket = true;

		const keyPath = join(profile, "key");
		if (stat(join(profile, "hyperidle-pg")) && !stat(keyPath)) {
			throw new Error(
				"Missing profile key. Restore the original key or start a fresh scratch profile.",
			);
		}
		const key = privateFile(keyPath, randomBytes(32).toString("hex"));
		if (!/^[!-~]+$/.test(key)) throw new Error("Invalid profile key");

		for (const name of ["hyperidle-pg", "installed-plugins", "runner", "spaces"]) {
			const path = join(profile, name);
			const entry = stat(path);
			if (entry && (!entry.isDirectory() || entry.uid !== process.getuid?.())) {
				throw new Error(`Unsafe profile directory: ${name}`);
			}
			if (!entry) mkdirSync(path, { mode: 0o700 });
			chmodSync(path, 0o700);
		}
		const { version } = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as {
			version: string;
		};
		const dbPath = join(profile, "hyperidle-pg");
		const migrations = join(root, "framework/db/drizzle");
		process.env.HYPERIDLE_API_KEY = key;
		process.env.HYPERIDLE_VERSION = version;
		process.env.DATABASE_URL = dbPath;
		process.env.HYPERIDLE_BUNDLED_PLUGINS_DIR = join(root, "plugins");
		if (await isDowngrade(dbPath, migrations))
			throw new Error("Database schema is newer than this host");
		await applyMigrations(dbPath, migrations);
		const bootstrap = await createPgliteDb(dbPath);
		try {
			await applyFactoryCoreState(bootstrap.db);
		} finally {
			await bootstrap.close();
		}
		if (stop.signal.aborted) return;
		server = await startServer(0, version);
		if (stop.signal.aborted) return;
		const port = getPort(server);
		const url = `http://127.0.0.1:${port}`;
		writeFileSync(
			temporary,
			JSON.stringify({ workspaceId, bootId: randomUUID(), protocol: 1, port }),
			{
				mode: 0o600,
				flag: "wx",
			},
		);
		renameSync(temporary, discovery);
		process.stderr.write(`Native workspace ready on port ${port} (host PID ${process.pid})\n`);

		while (!stop.signal.aborted) {
			if (!demo && restartRequested) {
				const health = await fetch(`${url}/api/health/auth`, {
					headers: { "X-API-Key": key },
					signal: AbortSignal.any([stop.signal, AbortSignal.timeout(2000)]),
				}).catch(() => undefined);
				const identity = health?.ok ? await health.json().catch(() => undefined) : undefined;
				if (identity?.userId && !stop.signal.aborted) {
					restartRequested = false;
					const proc = spawn(
						process.execPath,
						["--import", "tsx", join(root, "applications/runner/src/runner-entry.ts")],
						{
							cwd: root,
							detached: true,
							stdio: ["ignore", "inherit", "inherit", "pipe"],
							env: {
								...process.env,
								HYPERIDLE_SERVER_URL: url,
								HYPERIDLE_PARENT_FD: "3",
								HYPERIDLE_DATA_DIR: join(profile, "runner"),
								HYPERIDLE_SPACES_DIR: join(profile, "spaces"),
								HYPERIDLE_RUNNER_DRIZZLE_DIR: join(root, "framework/runner-db/drizzle"),
							},
						},
					);
					const pipe = proc.stdio[3];
					if (pipe && "end" in pipe) pipe.on("error", () => undefined);
					let settle!: () => void;
					const drained = new Promise<void>((resolve) => {
						settle = resolve;
					});
					const active = {
						pid: proc.pid,
						stop: () => {
							if (pipe && "end" in pipe) pipe.end();
						},
						drained,
					};
					runner = active;
					const finish = (message: string, clean: boolean) => {
						if (runner !== active) return;
						runner = undefined;
						if (pipe && "destroy" in pipe) pipe.destroy();
						process.stderr.write(
							`${message}.${stop.signal.aborted ? "" : ` Restart with kill -USR2 ${process.pid}.`}\n`,
						);
						if (stop.signal.aborted && !clean) process.exitCode = 1;
						settle();
					};
					proc.once("error", (error) => finish(`Runner launch failed (${error.message})`, false));
					proc.once("close", (code, signal) =>
						finish(
							`Runner stopped (${code === 78 ? "version refused" : `exit ${code ?? signal}`})`,
							code === 0,
						),
					);
				}
			}
			await delay(500, undefined, { signal: stop.signal }).catch(() => undefined);
		}
	} finally {
		try {
			if (ownsSocket) {
				for (const path of [discovery, temporary]) {
					try {
						rmSync(path, { force: true });
					} catch {
						process.stderr.write("Could not withdraw profile discovery\n");
						process.exitCode = 1;
					}
				}
			}
			if (runner) {
				const current = runner;
				current.stop();
				await waitDrain(
					current.pid ? `runner shutdown (PID ${current.pid})` : "runner shutdown",
					current.drained,
				);
			}
			if (server) {
				await waitDrain("workspace shutdown", server.dispose());
			}
		} finally {
			if (ownsSocket) await new Promise<void>((resolve) => owner.close(() => resolve()));
			closeSync(lock);
			process.off("SIGINT", requestStop);
			process.off("SIGTERM", requestStop);
			process.off("SIGUSR2", restartRunner);
		}
	}
}

run().catch((error: unknown) => {
	process.stderr.write(`Native workspace failed: ${formatError(error)}\n`);
	process.exitCode = 1;
});

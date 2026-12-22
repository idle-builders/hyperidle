import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { lstat, mkdtemp, readFile, realpath } from "node:fs/promises";
import { createConnection } from "node:net";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const root = resolve(import.meta.dirname, "../../..");
const UUID_RE = /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i;

function launch(label: string, command: string, args: string[], cwd: string) {
	const child = spawn(command, args, {
		cwd,
		detached: true,
		stdio: ["ignore", "inherit", "inherit"],
	});
	let spawned = false;
	child.once("spawn", () => {
		spawned = true;
	});
	const done = new Promise<{ spawned: boolean; error?: string }>((resolve) => {
		child.once("error", (error) =>
			resolve({ spawned, error: `${label} failed to launch: ${error.message}` }),
		);
		child.once("close", (code, signal) =>
			resolve({
				spawned,
				error: code === 0 ? undefined : `${label} stopped (${signal ?? `exit ${code}`})`,
			}),
		);
	});
	return { child, done };
}

function stopGroup(child: ChildProcess, signal: NodeJS.Signals) {
	if (child.pid === undefined) return;
	try {
		process.kill(-child.pid, signal);
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
	}
}

async function privateFile(profile: string, name: string) {
	const path = join(profile, name);
	const info = await lstat(path);
	if (!info.isFile() || info.nlink !== 1 || info.uid !== process.getuid?.() || info.mode & 0o077) {
		throw new Error(`Expected a private profile file: ${name}`);
	}
	return (await readFile(path, "utf8")).trim();
}

async function workspaceId(profile: string) {
	const id = await privateFile(profile, "workspace-id");
	if (!UUID_RE.test(id)) {
		throw new Error("Invalid workspace-id");
	}
	return id;
}

async function existingProfile(path: string) {
	const info = await lstat(resolve(path));
	if (!info.isDirectory() || info.uid !== process.getuid?.() || info.mode & 0o077) {
		throw new Error("Expected an existing private scratch profile");
	}
	const profile = await realpath(path);
	await workspaceId(profile);
	return profile;
}

async function readBootId(profile: string) {
	try {
		const parsed = JSON.parse(await privateFile(profile, "connection.json")) as unknown;
		if (
			parsed &&
			typeof parsed === "object" &&
			"bootId" in parsed &&
			typeof parsed.bootId === "string"
		) {
			return parsed.bootId;
		}
	} catch {
		return undefined;
	}
	return undefined;
}

async function hasHost(profile: string, signal: AbortSignal) {
	signal.throwIfAborted();
	const socketPath = join(profile, "host.sock");
	try {
		const info = await lstat(socketPath);
		if (!info.isSocket() || info.uid !== process.getuid?.()) {
			throw new Error("Expected a private profile socket");
		}
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
		throw error;
	}
	signal.throwIfAborted();
	return await new Promise<boolean>((resolve, reject) => {
		const socket = createConnection({ path: socketPath, signal });
		socket.setTimeout(2000, () => socket.destroy(new Error("Host socket timed out")));
		socket.once("connect", () => {
			socket.destroy();
			resolve(true);
		});
		socket.once("error", (error: NodeJS.ErrnoException) => {
			if (error.code === "ENOENT" || error.code === "ECONNREFUSED") resolve(false);
			else reject(error);
		});
	});
}

async function waitForHost(
	profile: string,
	stop: AbortSignal,
	options: { owned: boolean; excludeBootId?: string },
) {
	const deadline = AbortSignal.any([stop, AbortSignal.timeout(60_000)]);
	while (!deadline.aborted) {
		const live = await hasHost(profile, deadline).catch((error) => {
			if (deadline.aborted) return false;
			throw error;
		});
		if (deadline.aborted) break;
		if (!live) {
			if (!options.owned) throw new Error("Native host stopped before becoming ready");
		} else {
			try {
				const discovery = await privateFile(profile, "connection.json");
				const parsed = JSON.parse(discovery) as unknown;
				if (parsed && typeof parsed === "object") {
					const {
						port,
						protocol,
						bootId,
						workspaceId: discoveredId,
					} = parsed as Record<string, unknown>;
					if (
						protocol === 1 &&
						typeof bootId === "string" &&
						UUID_RE.test(bootId) &&
						bootId !== options.excludeBootId &&
						discoveredId === (await workspaceId(profile)) &&
						typeof port === "number" &&
						Number.isInteger(port) &&
						port > 0 &&
						port <= 65535
					) {
						const key = await privateFile(profile, "key");
						if (/^[!-~]+$/.test(key)) {
							const response = await fetch(`http://127.0.0.1:${port}/api/health/auth`, {
								headers: { "X-API-Key": key },
								redirect: "error",
								signal: AbortSignal.any([deadline, AbortSignal.timeout(2000)]),
							});
							if (response.ok) {
								const health = (await response.json()) as unknown;
								if (
									health &&
									typeof health === "object" &&
									"status" in health &&
									health.status === "ok" &&
									"userId" in health &&
									typeof health.userId === "string" &&
									discovery === (await privateFile(profile, "connection.json")) &&
									(await hasHost(profile, deadline))
								)
									return;
							} else {
								await response.body?.cancel().catch(() => undefined);
							}
						}
					}
				}
			} catch {
				// Discovery and authenticated health may become available at different times.
			}
		}
		await delay(250, undefined, { signal: deadline }).catch(() => undefined);
	}
	stop.throwIfAborted();
	throw new Error("Native host timed out waiting for authenticated readiness");
}

async function drain(processes: ReturnType<typeof launch>[]) {
	if (processes.length === 0) return;
	for (const { child } of processes) stopGroup(child, "SIGTERM");
	const timeout = setTimeout(() => {
		for (const { child } of processes) stopGroup(child, "SIGKILL");
	}, 30_000);
	try {
		await Promise.all(processes.map(({ done }) => done));
	} finally {
		clearTimeout(timeout);
	}
}

async function run(args: string[]) {
	const demo = args.length === 1 && args[0] === "--demo";
	const [option, path] = args;
	const advance =
		args.length === 2 && option === "--advance" && path !== undefined && path.length > 0;
	const reopen =
		args.length === 2 && option === "--profile" && path !== undefined && path.length > 0;
	if (args.length && !(demo || advance || reopen)) {
		throw new Error("Usage: npm run dev:native -- [--demo | --profile PATH | --advance PATH]");
	}
	if (process.platform !== "darwin") throw new Error("Native development requires macOS");
	if (Number(process.versions.node.split(".")[0]) < 24)
		throw new Error("Node 24 or later is required");
	if (!advance && spawnSync("cargo", ["--version"], { stdio: "ignore" }).status !== 0) {
		throw new Error("Cargo is unavailable. Install Rust or add Cargo to PATH.");
	}

	const profile = advance || reopen ? await existingProfile(path) : await mkdtemp("/tmp/hi-");
	process.stdout.write(`Native profile: ${profile}\n`);
	const nativeDir = join(root, "applications/native");
	const targetDir = resolve(nativeDir, process.env.CARGO_TARGET_DIR || "target");
	const demoModule = "./native-demo.js";
	const interrupted = Symbol("interrupted");
	const stop = new AbortController();
	const interrupt = () => stop.abort(interrupted);
	process.on("SIGINT", interrupt);
	process.on("SIGTERM", interrupt);
	let host: ReturnType<typeof launch> | undefined;
	let hostAborted = false;
	let build: ReturnType<typeof launch> | undefined;
	let window: ReturnType<typeof launch> | undefined;
	const cancelled = new Promise<void>((resolve) => {
		stop.signal.addEventListener("abort", () => resolve(), { once: true });
	});

	try {
		if (advance) {
			await privateFile(profile, "demo");
			if (!(await hasHost(profile, stop.signal)))
				throw new Error("Open the demo profile before advancing it");
			await waitForHost(profile, stop.signal, { owned: false });
			stop.signal.throwIfAborted();
			const { advanceDemo } = await import(demoModule);
			await advanceDemo(profile);
			return;
		}

		let previousBootId: string | undefined;
		if (!(await hasHost(profile, stop.signal))) {
			previousBootId = await readBootId(profile);
			host = launch(
				"Native host",
				process.execPath,
				[
					"--import",
					"tsx",
					join(root, "applications/desktop/src/native-local.ts"),
					profile,
					...(demo ? ["--demo"] : []),
				],
				root,
			);
			void host.done.then(({ error }) => {
				if (!stop.signal.aborted) {
					hostAborted = true;
					stop.abort(new Error(error ?? "Native host exited"));
				}
			});
		}
		await waitForHost(profile, stop.signal, {
			owned: Boolean(host),
			excludeBootId: previousBootId,
		});
		process.stdout.write("Native host ready\n");
		build = launch(
			"Native window build",
			"cargo",
			["build", "--locked", "--target-dir", targetDir],
			nativeDir,
		);
		const buildResult = await Promise.race([build.done, cancelled]);
		stop.signal.throwIfAborted();
		build = undefined;
		if (buildResult?.error) throw new Error(buildResult.error);

		if (demo) {
			const { seedDemo } = await import(demoModule);
			await seedDemo(profile);
		}
		stop.signal.throwIfAborted();
		window = launch(
			"Native window",
			join(targetDir, "debug/hyperidle-native"),
			["--profile", profile],
			nativeDir,
		);
		const windowResult = await Promise.race([window.done, cancelled]);
		stop.signal.throwIfAborted();
		window = undefined;
		if (windowResult?.error) {
			if (!(windowResult.spawned && host)) throw new Error(windowResult.error);
			process.stderr.write(`${windowResult.error}\n`);
		}
		if (host) {
			process.stdout.write("Native host is still running. Press Ctrl-C to stop it.\n");
			await cancelled;
			stop.signal.throwIfAborted();
		}
	} catch (error) {
		if (error !== interrupted) throw error;
	} finally {
		try {
			if (host) stopGroup(host.child, "SIGTERM");
			const [hostResult] = await Promise.all([
				host?.done,
				drain([build, window].filter((child) => child !== undefined)),
			]);
			if (!hostAborted && hostResult?.error) {
				process.stderr.write(`${hostResult.error}\n`);
				process.exitCode = 1;
			}
		} finally {
			process.off("SIGINT", interrupt);
			process.off("SIGTERM", interrupt);
		}
	}
}

run(process.argv.slice(2)).catch((error: unknown) => {
	process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
	process.exitCode = 1;
});

import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { mkdtemp, readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const root = resolve(import.meta.dirname, "../../..");

function launch(label: string, command: string, args: string[], cwd: string) {
	const child = spawn(command, args, {
		cwd,
		detached: true,
		stdio: ["ignore", "inherit", "inherit"],
	});
	const done = new Promise<string | undefined>((resolve) => {
		child.once("error", (error) => resolve(`${label} failed to launch: ${error.message}`));
		child.once("close", (code, signal) =>
			resolve(code === 0 ? undefined : `${label} stopped (${signal ?? `exit ${code}`})`),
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

async function waitForHost(profile: string, stop: AbortSignal) {
	const deadline = AbortSignal.any([stop, AbortSignal.timeout(60_000)]);
	while (!deadline.aborted) {
		try {
			const { port } = JSON.parse(await readFile(join(profile, "connection.json"), "utf8"));
			if (Number.isInteger(port) && port > 0 && port <= 65535) {
				const key = (await readFile(join(profile, "key"), "utf8")).trim();
				const response = await fetch(`http://127.0.0.1:${port}/api/health/auth`, {
					headers: { "X-API-Key": key },
					redirect: "error",
					signal: AbortSignal.any([deadline, AbortSignal.timeout(2000)]),
				});
				const health = await response.json();
				if (response.ok && health.status === "ok" && typeof health.userId === "string") return;
			}
		} catch {
			// Discovery and authenticated health may become available at different times.
		}
		await delay(250, undefined, { signal: deadline }).catch(() => undefined);
	}
	stop.throwIfAborted();
	throw new Error("Native host timed out waiting for authenticated readiness");
}

async function run(args: string[]) {
	const demo = args.length === 1 && args[0] === "--demo";
	if (args.length && !demo) throw new Error("Usage: npm run dev:native -- [--demo]");
	if (process.platform !== "darwin") throw new Error("Native development requires macOS");
	if (Number(process.versions.node.split(".")[0]) < 24)
		throw new Error("Node 24 or later is required");
	if (spawnSync("cargo", ["--version"], { stdio: "ignore" }).status !== 0) {
		throw new Error("Cargo is unavailable. Install Rust or add Cargo to PATH.");
	}

	const profile = await mkdtemp("/tmp/hi-");
	process.stdout.write(`Native profile: ${profile}\n`);
	const nativeDir = join(root, "applications/native");
	const targetDir = resolve(nativeDir, process.env.CARGO_TARGET_DIR || "target");
	const stop = new AbortController();
	let interrupted = false;
	const interrupt = () => {
		interrupted = true;
		stop.abort();
	};
	process.on("SIGINT", interrupt);
	process.on("SIGTERM", interrupt);
	const host = launch(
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
	void host.done.then((error) => stop.abort(new Error(error ?? "Native host exited")));
	let build: ReturnType<typeof launch> | undefined;
	let window: ReturnType<typeof launch> | undefined;
	const cancelled = new Promise<never>((_, reject) => {
		stop.signal.addEventListener("abort", () => reject(stop.signal.reason), { once: true });
	});

	try {
		await Promise.race([waitForHost(profile, stop.signal), cancelled]);
		process.stdout.write("Native host ready\n");
		build = launch(
			"Native window build",
			"cargo",
			["build", "--locked", "--target-dir", targetDir],
			nativeDir,
		);
		const buildError = await Promise.race([build.done, cancelled]);
		if (buildError) throw new Error(buildError);
		build = undefined;

		if (demo) {
			const demoModule = "./native-demo.js";
			await import(demoModule).then((module) => module.seedDemo(profile));
		}
		stop.signal.throwIfAborted();
		window = launch(
			"Native window",
			join(targetDir, "debug/hyperidle-native"),
			["--profile", profile],
			nativeDir,
		);
		const windowError = await Promise.race([window.done, cancelled]);
		window = undefined;
		if (windowError) throw new Error(windowError);
		process.stdout.write("Native host is still running. Press Ctrl-C to stop it.\n");
		await cancelled;
	} catch (error) {
		if (!interrupted) throw error;
	} finally {
		if (build) stopGroup(build.child, "SIGTERM");
		if (window) stopGroup(window.child, "SIGTERM");
		stopGroup(host.child, "SIGTERM");
		const [hostError] = await Promise.all([host.done, build?.done, window?.done]);
		if (interrupted && hostError) {
			process.stderr.write(`${hostError}\n`);
			process.exitCode = 1;
		}
		process.off("SIGINT", interrupt);
		process.off("SIGTERM", interrupt);
	}
}

run(process.argv.slice(2)).catch((error: unknown) => {
	process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
	process.exitCode = 1;
});

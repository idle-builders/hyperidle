/**
 * CLI entry point for the standalone runner process.
 *
 * Required environment variables:
 *   HYPERIDLE_SERVER_URL  — the core-api server to connect to
 *   HYPERIDLE_API_KEY     — the person's API key
 *   HYPERIDLE_DATA_DIR    — directory for runner-db and logs
 * Optional: HYPERIDLE_SPACES_DIR overrides the agent spaces directory.
 * Native host: HYPERIDLE_PARENT_FD=3 enables pipe lifetime and runner.sock ownership.
 *
 * IPC (Electron utilityProcess.fork):
 *   Receives  { type: "shutdown" }
 *   Receives  { type: "take", agentId: string, reqId?: string }
 *   Receives  { type: "state", agentId: string, reqId: string }
 *             → replies { type: "state", reqId: string, held: boolean, movedAway: boolean }
 */

import type { Server, Socket } from "node:net";
import { bootAgentExecution } from "@hyperidle/agent-execution";
import { createLogger } from "@hyperidle/diagnostics";
import { makeUncaughtExceptionHandler, makeUnhandledRejectionHandler } from "./crash-handlers.js";
import { RunnerVersionMismatch, resolveFreePort, startRunner } from "./index.js";
import { claimRunnerSocket, watchNativeParent } from "./native-lifetime.js";
import { connectRunnerControl, notifyDesktop } from "./runner-control.js";
import { runnerSpacesDirDefault } from "./runner-spaces-default.js";

const logger = createLogger({ pkg: "runner.entry" });

// Register crash handlers before anything else so no rejection goes unlogged.
process.on("uncaughtException", makeUncaughtExceptionHandler(logger));
process.on("unhandledRejection", makeUnhandledRejectionHandler(logger));

function needEnv(name: string): string {
	const v = process.env[name];
	if (!v) throw new Error(`Runner: required env var ${name} is not set`);
	return v;
}

const serverUrl = needEnv("HYPERIDLE_SERVER_URL");
const personKey = needEnv("HYPERIDLE_API_KEY");
const dataDir = needEnv("HYPERIDLE_DATA_DIR");

const mode = process.env.NODE_ENV ?? process.env.npm_lifecycle_event;
const devSpacesDefault = runnerSpacesDirDefault(mode, dataDir);
if (devSpacesDefault !== undefined) {
	process.env.HYPERIDLE_SPACES_DIR ??= devSpacesDefault;
}

// Wrapped in an IIFE so CJS output (esbuild) can compile top-level await.
void (async () => {
	logger.info("runner starting", { serverUrl, dataDir });

	const parentFd = process.env.HYPERIDLE_PARENT_FD;
	delete process.env.HYPERIDLE_PARENT_FD;
	const lifetime = new AbortController();
	process.on("SIGTERM", () => lifetime.abort("SIGTERM"));
	process.on("SIGINT", () => lifetime.abort("SIGINT"));

	let pipe: Socket | undefined;
	let owner: Server | undefined;
	let agentExecution: Awaited<ReturnType<typeof bootAgentExecution>> | undefined;
	let runner: Awaited<ReturnType<typeof startRunner>> | undefined;
	let ready = false;
	let stopping = false;

	function drainAndExit(signal: string, code = 0): void {
		if (stopping) return;
		stopping = true;
		logger.info("runner shutting down", { signal });
		void (async () => {
			try {
				try {
					try {
						await runner?.stop();
					} finally {
						await agentExecution?.dispose();
					}
				} finally {
					if (owner) await new Promise<void>((resolve) => owner?.close(() => resolve()));
					pipe?.destroy();
				}
				logger.info("runner stopped");
				process.exit(code);
			} catch (error) {
				logger.error("runner stop error", { error: String(error) });
				process.exit(1);
			}
		})();
	}

	try {
		if (parentFd !== undefined) {
			pipe = watchNativeParent(parentFd, (reason) => lifetime.abort(reason));
			// Yield past one I/O poll so an already-closed parent pipe aborts before claiming runner.sock.
			await new Promise((resolve) => setImmediate(resolve));
			lifetime.signal.throwIfAborted();
			owner = await claimRunnerSocket(dataDir, lifetime.signal, () => {
				if (!ready || stopping || !agentExecution) return {};
				return Object.fromEntries(
					agentExecution.adapters.pool
						.describe()
						.filter(({ type }) => type === "codex" || type === "claude-code")
						.map(({ type, discovery }) => [
							type === "claude-code" ? "claude" : type,
							discovery.disabled ? "unavailable" : discovery.state,
						]),
				);
			});
		}
		lifetime.signal.throwIfAborted();

		// Resolve the MCP bridge port first so agentExecution's mcpBaseUrl matches
		// the port the bridge server will actually listen on.
		const mcpPort = await resolveFreePort();
		lifetime.signal.throwIfAborted();

		agentExecution = await bootAgentExecution({ mcpBaseUrl: `http://127.0.0.1:${mcpPort}` });
		lifetime.signal.throwIfAborted();

		runner = await startRunner({
			serverUrl,
			personKey,
			dataDir,
			agentExecution,
			mcpPort,
			notifyDesktop,
			clientVersion: process.env.HYPERIDLE_VERSION,
		});

		const stop = connectRunnerControl(runner, logger, (signal) => drainAndExit(signal));
		lifetime.signal.addEventListener("abort", () => stop(String(lifetime.signal.reason)), {
			once: true,
		});
		lifetime.signal.throwIfAborted();

		await runner.start();
		if (lifetime.signal.aborted || stopping) return;
		ready = true;

		logger.info("runner started", {
			held: runner.heldAgentIds().length,
			movedAway: runner.movedAwayAgentIds().length,
		});
	} catch (err) {
		if (lifetime.signal.aborted) return drainAndExit(String(lifetime.signal.reason));
		if (err instanceof RunnerVersionMismatch) {
			logger.warn("runner stopped: version mismatch", { error: err.message });
			// Electron treats exit 0 as "stop restarting"; native host checks 78 for version refusal.
			return drainAndExit("version mismatch", pipe ? 78 : 0);
		}
		logger.error("runner start error", { error: String(err) });
		return drainAndExit("start failed", 1);
	}
})();

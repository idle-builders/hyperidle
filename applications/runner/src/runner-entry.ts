/**
 * CLI entry point for the standalone runner process.
 *
 * Required environment variables:
 *   HYPERIDLE_SERVER_URL  — the core-api server to connect to
 *   HYPERIDLE_API_KEY     — the person's API key
 *   HYPERIDLE_DATA_DIR    — directory for runner-db and logs
 * Optional: HYPERIDLE_SPACES_DIR overrides the agent spaces directory.
 *
 * IPC (Electron utilityProcess.fork):
 *   Receives  { type: "shutdown" }
 *   Receives  { type: "take", agentId: string, reqId?: string }
 *   Receives  { type: "state", agentId: string, reqId: string }
 *             → replies { type: "state", reqId: string, held: boolean, movedAway: boolean }
 */

import { bootAgentExecution } from "@hyperidle/agent-execution";
import { createLogger } from "@hyperidle/diagnostics";
import { makeUncaughtExceptionHandler, makeUnhandledRejectionHandler } from "./crash-handlers.js";
import { resolveFreePort, startRunner } from "./index.js";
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

	// Resolve the MCP bridge port first so agentExecution's mcpBaseUrl matches
	// the port the bridge server will actually listen on.
	const mcpPort = await resolveFreePort();
	const mcpBaseUrl = `http://127.0.0.1:${mcpPort}`;
	const agentExecution = await bootAgentExecution({ mcpBaseUrl });

	const runner = await startRunner({
		serverUrl,
		personKey,
		dataDir,
		agentExecution,
		mcpPort,
		notifyDesktop,
		clientVersion: process.env.HYPERIDLE_VERSION,
	});
	try {
		await runner.start();
	} catch (err) {
		// @lore: version mismatch exits 0 — the supervisor in main.ts only restarts on non-zero exit; a clean exit stops the restart loop.
		if (err instanceof Error && err.message.startsWith("Please update")) {
			logger.warn("runner stopped: version mismatch", { error: err.message });
			process.exit(0);
		}
		throw err;
	}

	const shutdown = connectRunnerControl(runner, logger, (signal) => {
		logger.info("runner shutting down", { signal });
		runner
			.stop()
			.then(() => {
				agentExecution.dispose();
				logger.info("runner stopped");
				process.exit(0);
			})
			.catch((err: unknown) => {
				agentExecution.dispose();
				logger.error("runner stop error", {
					error: err instanceof Error ? err.message : String(err),
				});
				process.exit(1);
			});
	});

	process.on("SIGTERM", () => shutdown("SIGTERM"));
	process.on("SIGINT", () => shutdown("SIGINT"));

	logger.info("runner started", {
		held: runner.heldAgentIds().length,
		movedAway: runner.movedAwayAgentIds().length,
	});
})();

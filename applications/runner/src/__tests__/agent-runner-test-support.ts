/**
 * Shared world for the runner's integration tests: a real `@hyperidle/remote-server` on a free
 * port, a migrated PGlite core DB, and a runner talking to it over real HTTP and WebSocket.
 * No agent program runs here — every admission fails before spawn. Agent runs are proven in the
 * real-harness lane.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import type { AgentExecutionBoot } from "@hyperidle/agent-execution";
import { type CoreDoor, createCoreDoor } from "@hyperidle/agent-orchestration";
import { applyMigrations, type HyperIdleDb } from "@hyperidle/db";
import { createServer } from "@hyperidle/remote-server/create-server";
import { vi } from "vitest";
import { type RunnerHandle, resolveFreePort, startRunner } from "../index.js";

/** Boot where no agent program is available, so every session admission fails. */
export function makeFailingBoot(): AgentExecutionBoot {
	const enforcementRegistry = {
		register: vi.fn(),
		get: vi.fn(),
		incrementForce: vi.fn(),
		unregister: vi.fn(),
	};
	return {
		mountMcpRouter: () => undefined,
		dispose: () => undefined,
		probeAgentLoginStatus: async () => ({ state: "unavailable" as const }),
		adapters: {
			pool: {
				select: () => null,
				release: vi.fn(),
				describeSelectFailure: () => "no program available",
				isAtCapacity: () => false,
			} as never,
			harnessRuntime: {
				enforcementRegistry,
				createReturnGate: () => ({ observe: vi.fn(), returned: false }),
				evaluateReturn: () => "not_returned" as const,
				provisionReturnHook: vi.fn(async () => undefined),
				writeCliMcpConfig: vi.fn(async () => ({})),
				writePluginStdioMcpEntries: vi.fn(() => []),
				openMcpBridge: vi.fn(async () => ({ token: "stub-token", url: "http://stub" })),
				closeMcpBridge: vi.fn(async () => undefined),
			} as never,
			returnStatusTool: { forRegistry: () => ({ name: "return_status" }) as never },
		},
	};
}

/** Poll `probe` every 25ms until it returns something truthy. */
export async function waitFor<T>(
	what: string,
	probe: () => Promise<T | false | undefined | null>,
	timeoutMs = 10_000,
): Promise<T> {
	const deadline = Date.now() + timeoutMs;
	for (;;) {
		const found = await probe();
		if (found) return found;
		if (Date.now() > deadline) throw new Error(`timed out waiting for: ${what}`);
		await new Promise((resolve) => setTimeout(resolve, 25));
	}
}

const CORE_MIGRATIONS_FOLDER = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../../../../framework/db/drizzle",
);

/** Create a migrated PGlite core DB in `<dataDir>/core-pg`. */
export async function makeCorePgDb(
	dataDir: string,
): Promise<{ db: HyperIdleDb; close(): Promise<void> }> {
	const corePgDir = path.join(dataDir, "core-pg");
	await applyMigrations(corePgDir, CORE_MIGRATIONS_FOLDER);
	const { createPgliteDb } = await import("@hyperidle/db");
	return createPgliteDb(corePgDir);
}

const SERVER_KEY = "runner-test-server-key";

/** Boot the real server on a free port over `db`. */
export async function startTestServer(
	db: HyperIdleDb,
): Promise<{ url: string; dispose(): Promise<void> }> {
	vi.stubEnv("HYPERIDLE_API_KEY", SERVER_KEY);
	const handle = await createServer(0, { db });
	const address = handle.httpServer.address();
	if (!address || typeof address === "string") throw new Error("server did not bind TCP address");
	return {
		url: `http://127.0.0.1:${address.port}`,
		dispose: () => handle.dispose(),
	};
}

export interface RunnerWorld {
	/** Not started on boot — tests start it when they want the runner on. */
	readonly runner: Pick<RunnerHandle, "start" | "stop">;
	/** Door for the test to act as the person. */
	readonly door: CoreDoor;
	stop(): Promise<void>;
	/** Stop the runner and start a fresh one against the same server and data — a process restart. */
	restartRunner(): Promise<void>;
}

/** A real server plus a runner (not yet started) that talks to it over HTTP. */
export async function bootRunnerWorld(
	db: HyperIdleDb,
	personKey: string,
	dataDir: string,
): Promise<RunnerWorld> {
	const tempSpacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-world-spaces-"));
	vi.stubEnv("HYPERIDLE_SPACES_DIR", tempSpacesDir);
	const server = await startTestServer(db);

	const boot = async (): Promise<RunnerHandle> =>
		startRunner({
			serverUrl: server.url,
			personKey,
			dataDir,
			agentExecution: makeFailingBoot(),
			mcpPort: await resolveFreePort(),
		});
	let current = await boot();
	let stopped = false;

	return {
		get runner() {
			return current;
		},
		door: createCoreDoor(fetch, `${server.url}/api`),
		async stop() {
			if (stopped) return;
			stopped = true;
			await current.stop();
			await server.dispose();
			fs.rmSync(tempSpacesDir, { recursive: true, force: true });
		},
		async restartRunner() {
			await current.stop();
			current = await boot();
			await current.start();
		},
	};
}

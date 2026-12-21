/**
 * Shared world for the runner's integration tests: a real `@hyperidle/remote-server` on a free
 * port, a migrated PGlite core DB, and a runner talking to it over real HTTP and WebSocket.
 * No agent program runs here — every admission fails before spawn. Agent runs are proven in the
 * real-harness lane.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { AgentExecutionBoot } from "@hyperidle/agent-execution";
import { type CoreDoor, createCoreDoor } from "@hyperidle/agent-orchestration";
import type { HyperIdleDb } from "@hyperidle/db";
import { checkin as checkinCoreDb, checkout as checkoutCoreDb } from "@hyperidle/db/test-pool";
import { createServer } from "@hyperidle/remote-server/create-server";
import type { RunnerDb } from "@hyperidle/runner-db";
import {
	checkin as checkinRunnerDb,
	checkout as checkoutRunnerDb,
} from "@hyperidle/runner-db/test-pool";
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

export function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((settle) => {
		resolve = settle;
	});
	return { promise, resolve };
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

/**
 * Check out a pre-warmed, pre-migrated in-memory core DB from the per-worker pool.
 * Faster than creating a file-based PGlite per test — avoids repeated WASM boots.
 * The returned `close()` returns the instance to the pool (does not close PGlite).
 */
export async function makeCorePgDb(
	_dataDir?: string,
): Promise<{ db: HyperIdleDb; close(): Promise<void> }> {
	const instance = await checkoutCoreDb();
	return {
		db: instance.db,
		close: async () => checkinCoreDb(instance),
	};
}

/**
 * Check out a pre-warmed, pre-migrated in-memory runner DB from the per-worker pool.
 * Pass the returned `db` as `_runnerDb` to `startRunner` to skip per-call migrations.
 * The returned `release()` returns the instance to the pool (does not close PGlite).
 */
export async function makeRunnerDb(): Promise<{ db: RunnerDb; release(): void }> {
	const instance = await checkoutRunnerDb();
	return {
		db: instance.db,
		release: () => checkinRunnerDb(instance),
	};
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

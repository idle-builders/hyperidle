/**
 * streamEvents terminates when session exits via signal (SIGTERM/SIGKILL).
 *
 * When returnGate is set but the process was killed, the gate check must NOT
 * run — the bridge is unreachable and sendReq would hang forever.
 */

import type { ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import { describe, expect, test, vi } from "vitest";
import { CodexAppServerAdapter } from "../codex-app-server-adapter.js";

/** Build a stub ChildProcess that never emits anything. */
function stubChild(): ChildProcess {
	const proc = new EventEmitter() as ChildProcess;
	(proc as unknown as { stdout: unknown }).stdout = new EventEmitter();
	(proc as unknown as { stderr: unknown }).stderr = new EventEmitter();
	(proc as unknown as { stdin: unknown }).stdin = { write: vi.fn() };
	(proc as unknown as { pid: number }).pid = 99999;
	proc.kill = vi.fn() as unknown as typeof proc.kill;
	return proc;
}

describe("CodexAppServerAdapter.streamEvents — SIGTERM exit", () => {
	test("stream ends immediately when stopping is set (graceful exit, code 0), even with returnGate", async () => {
		// fetchFn that never resolves — if gate check runs, the stream would hang.
		const hangingFetch = vi.fn(() => new Promise<Response>(() => {}));
		const adapter = new CodexAppServerAdapter({ fetchFn: hangingFetch });

		// Inject a fake session: process exited cleanly (code 0, no signal) but
		// stopSession was called first — stopping is non-null.
		const fakeSession = {
			child: stubChild(),
			done: true,
			notificationLines: [],
			stderrLines: [],
			notifyStream: null,
			resolveStop: null,
			stopping: Promise.resolve({ outcome: "stopped" as const, tokenUsage: { byTier: {} } }),
			exitCode: 0,
			exitSignal: null,
			pendingRequests: new Map(),
			nextReqId: 1,
			modelTier: "workhorse" as const,
			configSessionId: "cfg-stopping",
			returnGate: {
				bridgeToken: "tok",
				mcpUrl: "http://localhost:9999",
				forceBudget: 2,
				fetchFn: hangingFetch,
			},
			gateForceCount: 0,
		};
		(adapter as unknown as { sessions: Map<string, typeof fakeSession> }).sessions.set(
			"sess-stopping",
			fakeSession,
		);

		const events: unknown[] = [];
		const collect = async () => {
			for await (const ev of adapter.streamEvents({ sessionId: "sess-stopping" })) {
				events.push(ev);
			}
		};

		// If the stream hangs, this race rejects after 200ms.
		await Promise.race([
			collect(),
			new Promise<void>((_, reject) =>
				setTimeout(() => reject(new Error("streamEvents did not terminate")), 200),
			),
		]);

		// Gate must not have been contacted.
		expect(hangingFetch).not.toHaveBeenCalled();
	});

	test("stream ends immediately when exitSignal is set, even with returnGate", async () => {
		// fetchFn that never resolves — if gate check runs, the stream would hang.
		const hangingFetch = vi.fn(() => new Promise<Response>(() => {}));
		const adapter = new CodexAppServerAdapter({ fetchFn: hangingFetch });

		// Inject a fake session into the private sessions map.
		const fakeSession = {
			child: stubChild(),
			done: true,
			notificationLines: [],
			stderrLines: [],
			notifyStream: null,
			resolveStop: null,
			stopping: null,
			exitCode: null,
			exitSignal: "SIGTERM",
			pendingRequests: new Map(),
			nextReqId: 1,
			modelTier: "workhorse" as const,
			configSessionId: "cfg-1",
			returnGate: {
				bridgeToken: "tok",
				mcpUrl: "http://localhost:9999",
				forceBudget: 2,
				fetchFn: hangingFetch,
			},
			gateForceCount: 0,
		};
		(adapter as unknown as { sessions: Map<string, typeof fakeSession> }).sessions.set(
			"sess-sigterm",
			fakeSession,
		);

		const events: unknown[] = [];
		const collect = async () => {
			for await (const ev of adapter.streamEvents({ sessionId: "sess-sigterm" })) {
				events.push(ev);
			}
		};

		// If the stream hangs, this race rejects after 200ms.
		await Promise.race([
			collect(),
			new Promise<void>((_, reject) =>
				setTimeout(() => reject(new Error("streamEvents did not terminate")), 200),
			),
		]);

		// Gate must not have been contacted.
		expect(hangingFetch).not.toHaveBeenCalled();
	});
});

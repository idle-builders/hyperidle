/**
 * When codex emits a "warning" notification about model metadata not found,
 * streamEvents yields an error event and stopSession reports "crashed" so the
 * classifier can route it to "agent" (no retry, one note with the reason).
 *
 * Before the fix, parseNotificationToEvent returned null for method:"warning",
 * and buildResult always returned "completed" for exit code 0 — a bad model
 * fell through to evaluateReturn → not_returned → "It ran but did not finish".
 */
import type { ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import { describe, expect, test } from "vitest";
import { CodexAppServerAdapter } from "../codex-app-server-adapter.js";

/** Minimal text of the model-metadata-not-found warning codex emits. */
const MODEL_NOT_FOUND_MSG =
	"Model metadata for `gpt-nonexistent-model-x` not found. Defaulting to fallback metadata; this can degrade performance and cause issues.";

const MODEL_NOT_FOUND_NOTIFICATION = JSON.stringify({
	method: "warning",
	params: { message: MODEL_NOT_FOUND_MSG },
});

function stubChild(): ChildProcess {
	const proc = new EventEmitter() as ChildProcess;
	(proc as unknown as { stdout: unknown }).stdout = new EventEmitter();
	(proc as unknown as { stderr: unknown }).stderr = new EventEmitter();
	(proc as unknown as { stdin: unknown }).stdin = { write: () => {} };
	(proc as unknown as { pid: number }).pid = 99999;
	proc.kill = (() => true) as unknown as typeof proc.kill;
	return proc;
}

describe("CodexAppServerAdapter — model-not-found warning", () => {
	test("warning notification yields an error event carrying the message", async () => {
		const adapter = new CodexAppServerAdapter({});

		const fakeSession = {
			child: stubChild(),
			done: true,
			notificationLines: [MODEL_NOT_FOUND_NOTIFICATION],
			stderrLines: [],
			notifyStream: null,
			resolveStop: null,
			stopping: null,
			exitCode: 0,
			exitSignal: null,
			pendingRequests: new Map(),
			nextReqId: 1,
			modelTier: "workhorse" as const,
			configSessionId: "cfg-model-not-found",
			returnGate: undefined,
			gateForceCount: 0,
			modelNotFoundWarning: true,
		};

		(adapter as unknown as { sessions: Map<string, typeof fakeSession> }).sessions.set(
			"sess-model-not-found",
			fakeSession,
		);

		const events: Array<{ type: string; message?: string; code?: string }> = [];
		for await (const ev of adapter.streamEvents({ sessionId: "sess-model-not-found" })) {
			events.push(ev as { type: string; message?: string; code?: string });
		}

		const errorEvents = events.filter((e) => e.type === "error");
		expect(errorEvents.length, "must yield at least one error event").toBeGreaterThan(0);
		expect(errorEvents[0]?.message?.toLowerCase()).toContain("model metadata for");
		expect(errorEvents[0]?.code).toBe("CliStderr");
	});

	test("stopSession returns crashed when modelNotFoundWarning is set (exit code 0)", async () => {
		const adapter = new CodexAppServerAdapter({});

		const fakeSession = {
			child: stubChild(),
			done: true,
			notificationLines: [MODEL_NOT_FOUND_NOTIFICATION],
			stderrLines: [],
			notifyStream: null,
			resolveStop: null,
			stopping: null,
			exitCode: 0,
			exitSignal: null,
			pendingRequests: new Map(),
			nextReqId: 1,
			modelTier: "workhorse" as const,
			configSessionId: "cfg-model-not-found-stop",
			returnGate: undefined,
			gateForceCount: 0,
			modelNotFoundWarning: true,
		};

		(adapter as unknown as { sessions: Map<string, typeof fakeSession> }).sessions.set(
			"sess-model-not-found-stop",
			fakeSession,
		);

		const result = await adapter.stopSession({ sessionId: "sess-model-not-found-stop" });
		expect(result.outcome).toBe("crashed");
	});
});

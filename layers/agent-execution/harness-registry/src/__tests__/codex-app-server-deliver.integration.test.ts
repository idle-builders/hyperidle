/**
 * codex-app-server-deliver — real-binary test for mid-turn steer via app-server.
 *
 * Starts a codex session, waits 3 s on a timer, then delivers a mid-turn message.
 * Verifies the delivered text reaches the model's final response.
 *
 * LOCAL-ONLY LANE — needs real codex binary + ChatGPT subscription auth.
 */

import {
	type HarnessEvent,
	mcpNamespacedToolName,
	type SessionConfig,
} from "@hyperidle/harness-protocol";
import { ensureSandboxGitRepo } from "@hyperidle/run-orchestration";
import { describe, expect, test } from "vitest";
import { CodexAppServerAdapter } from "../codex-app-server-adapter.js";
import { createHarnessSandbox, requireHarnessAuthed } from "./harness-sandbox.js";
import { HARNESS_TEST_MODELS, requireHarness } from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";
import { driveWaitingRun, waitingRunBreaks } from "./waiting-run.js";

const { track } = trackHarnessSessions();

describe("CodexAppServerAdapter deliver (real binary)", () => {
	requireHarness("codex");

	test("mid-run deliver reaches the model's response", async () => {
		await requireHarnessAuthed("codex");

		const sandbox = createHarnessSandbox("codex-appserver-deliver");

		try {
			await ensureSandboxGitRepo(sandbox.path);

			const config: SessionConfig = {
				sessionId: `codex-steer-${Math.random().toString(36).slice(2, 10)}`,
				sandboxPath: sandbox.path,
				assembledPrompt: "You are a test assistant.",
				// Long bash sleep gives the timer time to deliver a steer before turn completes
				instruction:
					"Run exactly this bash command: `sleep 10 && echo DONE`. " +
					"After it finishes, reply with a single sentence about what happened.",
				modelTier: "workhorse" as const,
				tools: [],
				selectedModel: HARNESS_TEST_MODELS.codex.model,
				mcpConnectionInfo: undefined,
			};

			const adapter = new CodexAppServerAdapter();
			const handle = await adapter.startSession(config);
			track(adapter, handle);

			const events: HarnessEvent[] = [];

			// Collect all events (completes when turn/completed arrives or process exits)
			const collectEvents = async (): Promise<void> => {
				for await (const ev of adapter.streamEvents(handle)) {
					events.push(ev);
				}
			};

			// Deliver steer 3 s after startSession — the bash sleep is 10 s so the
			// turn is still running and activeTurnId is already set by the time this fires.
			const deliverAfterDelay = async (): Promise<void> => {
				await new Promise<void>((resolve) => setTimeout(resolve, 3000));
				await adapter.deliver(handle, "STEER: include the word KANGAROO in your final reply.");
			};

			await Promise.all([collectEvents(), deliverAfterDelay()]);
			const stopResult = await adapter.stopSession(handle);

			const text = events
				.filter((e) => e.type === "completion")
				.map((e) => (e as { type: "completion"; text: string }).text)
				.join("");

			expect(text, "delivered text must appear in the final response").toMatch(/KANGAROO/i);
			expect(stopResult.outcome).toBe("completed");
		} finally {
			await sandbox.cleanup();
		}
	}, 120_000);

	test("a waiting run keeps its session, takes the answer, and resumes by id after a kill", async () => {
		await requireHarnessAuthed("codex");
		const sandbox = createHarnessSandbox("codex-appserver-waiting");
		try {
			await ensureSandboxGitRepo(sandbox.path);
			const seen = await driveWaitingRun({
				makeAdapter: () => new CodexAppServerAdapter(),
				config: {
					sessionId: `codex-wait-${Math.random().toString(36).slice(2, 10)}`,
					sandboxPath: sandbox.path,
					assembledPrompt: "You are a test assistant.",
					modelTier: "workhorse",
					tools: [],
					selectedModel: HARNESS_TEST_MODELS.codex.model,
				},
				track,
				connect: async ({ url, token }) => ({
					mcpConnectionInfo: { url, token },
					mcpTokenEnv: { HYPERIDLE_MCP_TOKEN: token },
				}),
				toolName: mcpNamespacedToolName,
			});
			expect(waitingRunBreaks(seen)).toEqual([]);
		} finally {
			await sandbox.cleanup();
		}
	}, 300_000);
});

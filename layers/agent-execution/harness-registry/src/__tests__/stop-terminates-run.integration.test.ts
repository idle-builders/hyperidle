/**
 * stop-terminates-run — harness-lane proof that stopSession causes streamEvents
 * to terminate promptly for every supported harness.
 *
 * Bug reproduced: codex app-server could exit with code 0 (no signal) after
 * SIGTERM while a return gate was configured; streamEvents then tried to start
 * a new turn on the dead process and hung forever.
 *
 * Proves the fix by starting a long-running session (sleep prompt) and asserting
 * that stopSession + streamEvents both complete within a few seconds.
 *
 * LOCAL-ONLY LANE — needs real CLI binaries and real LLM credentials.
 * claude and cursor-agent fail on sign-in on the CI machine; codex and opencode must pass.
 */

import type { HarnessEvent, SessionConfig } from "@hyperidle/harness-protocol";
import { ensureSandboxGitRepo } from "@hyperidle/run-orchestration";
import { describe, expect, test } from "vitest";
import {
	createHarnessSandbox,
	provisionClaudeSandbox,
	requireHarnessAuthed,
} from "./harness-sandbox.js";
import { productionHarnessAdapter } from "./production-cli-config.js";
import {
	HARNESS_TEST_MODELS,
	requireHarness,
	type SupportedHarnessName,
} from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";

const { track } = trackHarnessSessions();

interface StopCase {
	readonly name: SupportedHarnessName;
	/** Builds (and later cleans up) the harness sandbox. */
	readonly buildSandbox: () => Promise<{ sandboxPath: string; cleanup: () => Promise<void> }>;
}

const CASES: readonly StopCase[] = [
	{
		name: "codex",
		async buildSandbox() {
			const s = createHarnessSandbox("stop-codex");
			await ensureSandboxGitRepo(s.path);
			return { sandboxPath: s.path, cleanup: s.cleanup };
		},
	},
	{
		name: "opencode",
		async buildSandbox() {
			const s = createHarnessSandbox("stop-opencode");
			await ensureSandboxGitRepo(s.path);
			return { sandboxPath: s.path, cleanup: s.cleanup };
		},
	},
	{
		name: "claude",
		async buildSandbox() {
			const s = createHarnessSandbox("stop-claude");
			provisionClaudeSandbox(s.path);
			return { sandboxPath: s.path, cleanup: s.cleanup };
		},
	},
	{
		name: "cursor-agent",
		async buildSandbox() {
			const s = createHarnessSandbox("stop-cursor");
			return { sandboxPath: s.path, cleanup: s.cleanup };
		},
	},
];

describe("stopSession terminates streamEvents promptly (all harnesses)", () => {
	requireHarness("codex", "opencode", "claude", "cursor-agent");

	test.each(CASES)(
		"$name: stop after 2 s ends the stream and returns a terminal outcome",
		async ({ name, buildSandbox }) => {
			await requireHarnessAuthed(name);

			const { sandboxPath, cleanup } = await buildSandbox();
			try {
				const config: SessionConfig = {
					sessionId: `stop-${name}-${Math.random().toString(36).slice(2, 10)}`,
					sandboxPath,
					assembledPrompt: "You are a test assistant.",
					// Long sleep — gives us time to stop the session before the LLM finishes.
					instruction:
						"Run exactly this bash command: `sleep 60`. " + "After it finishes, reply with DONE.",
					modelTier: "workhorse" as const,
					tools: [],
					selectedModel: HARNESS_TEST_MODELS[name].model,
					mcpConnectionInfo: undefined,
				};

				const adapter = productionHarnessAdapter(name);
				const handle = await adapter.startSession(config);
				track(adapter, handle);

				const events: HarnessEvent[] = [];
				let streamDone = false;

				const collectEvents = async (): Promise<void> => {
					for await (const ev of adapter.streamEvents(handle)) {
						events.push(ev);
					}
					streamDone = true;
				};

				// Stop the session 2 s after start. streamEvents must unblock within 10 s of the stop.
				const stopAndAssert = async (): Promise<void> => {
					await new Promise<void>((resolve) => setTimeout(resolve, 2000));
					const stopResult = await adapter.stopSession(handle);
					// Give the stream up to 10 s to finish after stopSession returns.
					const deadline = Date.now() + 10_000;
					while (!streamDone && Date.now() < deadline) {
						await new Promise<void>((resolve) => setTimeout(resolve, 100));
					}
					expect(streamDone, `${name}: streamEvents must terminate after stopSession`).toBe(true);
					expect(
						stopResult.outcome,
						`${name}: stopSession must return a terminal outcome`,
					).toBeTruthy();
				};

				await Promise.all([collectEvents(), stopAndAssert()]);
			} finally {
				await cleanup();
			}
		},
		60_000,
	);
});

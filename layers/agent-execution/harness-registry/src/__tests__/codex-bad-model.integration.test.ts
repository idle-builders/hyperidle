/**
 * Harness-lane test: codex with an unknown model emits the API error event.
 *
 * The OpenAI API rejects the model via method:"error" (willRetry:false). The
 * adapter surfaces this as an error event in streamEvents; the provisioner uses
 * that event to detect the crash, not stopSession's outcome.
 *
 * LOCAL-ONLY LANE — needs real codex binary + ChatGPT subscription auth.
 *
 * Captured 2026-12-05 using: requireHarnessAuthed("codex") against a live login.
 */

import type { HarnessEvent, SessionConfig } from "@hyperidle/harness-protocol";
import { ensureSandboxGitRepo } from "@hyperidle/run-orchestration";
import { describe, expect, test } from "vitest";
import { CodexAppServerAdapter } from "../codex-app-server-adapter.js";
import { createHarnessSandbox, requireHarnessAuthed } from "./harness-sandbox.js";
import { requireHarness } from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";

// Captured 2026-12-05: exact message from method:"error" notification when the OpenAI API rejects the model
const EXPECTED_ERROR_MSG =
	"The 'gpt-nonexistent-model-x' model is not supported when using Codex with a ChatGPT account.";

const { track } = trackHarnessSessions();

describe("CodexAppServerAdapter — unknown model (real binary)", () => {
	requireHarness("codex");

	test("unknown model emits API error event with rejection message", async () => {
		await requireHarnessAuthed("codex");

		const sandbox = createHarnessSandbox("codex-bad-model");

		try {
			await ensureSandboxGitRepo(sandbox.path);

			const config: SessionConfig = {
				sessionId: `codex-bad-model-${Math.random().toString(36).slice(2, 10)}`,
				sandboxPath: sandbox.path,
				assembledPrompt: "You are a test assistant.",
				instruction: "Say the word pong.",
				modelTier: "workhorse" as const,
				tools: [],
				// A model unknown to both codex's local registry and the API.
				selectedModel: "gpt-nonexistent-model-x",
				mcpConnectionInfo: undefined,
			};

			const adapter = new CodexAppServerAdapter();
			const handle = await adapter.startSession(config);
			track(adapter, handle);

			const events: HarnessEvent[] = [];
			for await (const ev of adapter.streamEvents(handle)) {
				events.push(ev);
			}

			await adapter.stopSession(handle);

			const errorEvents = events.filter((e) => e.type === "error") as Array<{
				type: "error";
				message: string;
				code: string;
			}>;

			expect(errorEvents.length, "must yield at least one error event").toBeGreaterThan(0);
			expect(errorEvents[0]?.message).toBe(EXPECTED_ERROR_MSG);
		} finally {
			await sandbox.cleanup();
		}
	}, 120_000);
});

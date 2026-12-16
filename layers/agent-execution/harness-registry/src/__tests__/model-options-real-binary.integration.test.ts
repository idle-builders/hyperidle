/**
 * The per-model options an agent is configured with reach its harness, and the
 * harness confirms it applied them.
 *
 * ⚠️ LOCAL-ONLY LANE — the serial `harness` project. Real binaries, real logins.
 *
 * `model-options.ts` already declares each harness's option keys and how each
 * one is carried, with a compile-time coupling that fails `npm run check` if a
 * key has no carrier or a carrier has no key. What it never had is the other
 * half — evidence that the harness on the far end actually honoured the value.
 * That is the same gap that let the model itself be silently discarded, so it is
 * closed the same way: drive the production adapter and read the harness's own
 * report back.
 *
 * Coverage:
 *   claude  `--effort` — its `/model` command reports the effort in force.
 *   codex   `model_reasoning_effort` — its session rollout JSONL records `effort`.
 */

import { execFileSync, spawn } from "node:child_process";
import * as path from "node:path";
import type { HarnessEvent, SessionConfig } from "@hyperidle/harness-protocol";
import { describe, expect, test } from "vitest";
import { CliHarnessAdapter } from "../cli-harness-adapter.js";
import { createHarnessSandbox, provisionClaudeSandbox } from "./harness-sandbox.js";
import {
	codexTurnContext,
	productionCliConfig,
	productionHarnessAdapter,
} from "./production-cli-config.js";
import { requireHarness } from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";

const { track } = trackHarnessSessions();

const CLAUDE_CLI_CONFIG = productionCliConfig("claude");

/** The real `spawn`, with the child's stdout duplicated into `sink`. */
function teeingSpawn(sink: { text: string }): typeof spawn {
	return ((...args: Parameters<typeof spawn>) => {
		const child = spawn(...args);
		child.stdout?.on("data", (chunk: Buffer | string) => {
			sink.text += typeof chunk === "string" ? chunk : chunk.toString("utf-8");
		});
		return child;
	}) as typeof spawn;
}

function jsonLines(text: string): Record<string, unknown>[] {
	const out: Record<string, unknown>[] = [];
	for (const line of text.split("\n")) {
		const trimmed = line.trim();
		if (!trimmed.startsWith("{")) continue;
		try {
			const parsed = JSON.parse(trimmed);
			if (parsed && typeof parsed === "object") out.push(parsed as Record<string, unknown>);
		} catch {
			// partial line — the value we want lands on a line of its own
		}
	}
	return out;
}

async function runSession(
	config: ReturnType<typeof productionCliConfig>,
	sessionConfig: Omit<SessionConfig, "modelTier" | "tools">,
): Promise<{ stdout: string; events: HarnessEvent[] }> {
	const sink = { text: "" };
	const adapter = new CliHarnessAdapter(config, { spawnFn: teeingSpawn(sink) });
	const handle = track(
		adapter,
		await adapter.startSession({
			...sessionConfig,
			modelTier: "workhorse" as const,
			tools: [],
		} as SessionConfig),
	);
	const events: HarnessEvent[] = [];
	for await (const ev of adapter.streamEvents(handle)) {
		events.push(ev);
	}
	await adapter.stopSession(handle);
	return { stdout: sink.text, events };
}

function sessionId(prefix: string): string {
	return `${prefix}-${Math.random().toString(36).slice(2, 10)}`;
}

// ── claude ────────────────────────────────────────────────────────────────────

describe("[harness:claude] the configured effort is the effort claude runs with", () => {
	requireHarness("claude");

	test("asking for low and then max each comes back stated by claude itself", async () => {
		const seen: string[] = [];
		for (const effort of ["low", "max"]) {
			const sandbox = createHarnessSandbox("model-opt-claude");
			const sandboxPath = sandbox.path;
			try {
				provisionClaudeSandbox(sandboxPath);
				// `/model` is claude's own account of the session it is in — the model
				// and the effort in force. It is answered locally, so this proof costs
				// nothing and cannot be confused with the model's opinion of itself.
				const { stdout } = await runSession(CLAUDE_CLI_CONFIG, {
					sessionId: sessionId("model-opt-claude"),
					sandboxPath,
					assembledPrompt: "/model",
					instruction: "/model",
					selectedModel: "haiku",
					modelOptions: { effort },
					mcpConnectionInfo: undefined,
				});
				const result = jsonLines(stdout).find((o) => o.type === "result");
				const text = typeof result?.result === "string" ? result.result : "";
				expect(text, `claude said nothing about the session for --effort ${effort}`).toContain(
					"effort:",
				);
				expect(text).toContain(`effort: ${effort}`);
				seen.push(text);
			} finally {
				await sandbox.cleanup();
			}
		}
		// Two different asks produced two different answers — the option steers.
		expect(seen[0]).not.toBe(seen[1]);
	}, 240_000);
});

// ── codex ─────────────────────────────────────────────────────────────────────

function provisionCodexRepo(sandboxPath: string): void {
	execFileSync("git", ["init"], { cwd: sandboxPath, stdio: "ignore" });
	execFileSync("git", ["commit", "--allow-empty", "-m", "init"], {
		cwd: sandboxPath,
		stdio: "ignore",
		env: {
			...process.env,
			GIT_AUTHOR_NAME: "t",
			GIT_AUTHOR_EMAIL: "t@t",
			GIT_COMMITTER_NAME: "t",
			GIT_COMMITTER_EMAIL: "t@t",
		},
	});
}

describe("[harness:codex] the configured reasoning effort is the effort codex runs with", () => {
	requireHarness("codex");

	test("two different efforts each come back recorded by codex for the turn it ran", async () => {
		// NEITHER value may be the one already in play, or a broken carrier passes
		// by coincidence: codex's own default effort may equal either one, so
		// asking for the same value would prove nothing. Two asks, both different
		// from each other, is what makes a dropped option impossible to miss.
		//
		// effort is delivered via -c model_reasoning_effort=<v> (modelOptionArgv).
		// Model and effort are verified from the JSONL turn_context entry (ephemeral: false
		// is the production default; with no agent space the owner-login CODEX_HOME is <sandbox>/.codex-owner).
		const seen: string[] = [];
		for (const effort of ["low", "xhigh"]) {
			const sandbox = createHarnessSandbox("model-opt-codex");
			const sandboxPath = sandbox.path;
			try {
				provisionCodexRepo(sandboxPath);
				const adapter = productionHarnessAdapter("codex");
				const handle = track(
					adapter,
					await adapter.startSession({
						sessionId: sessionId("model-opt-codex"),
						sandboxPath,
						assembledPrompt: "Reply with exactly the token OPTION_OK and nothing else.",
						instruction: "Reply with exactly the token OPTION_OK and nothing else.",
						selectedModel: "gpt-5.6-luna",
						modelOptions: { model_reasoning_effort: effort },
						mcpConnectionInfo: undefined,
						modelTier: "workhorse" as const,
						tools: [],
					} as SessionConfig),
				);
				for await (const _ev of adapter.streamEvents(handle)) {
					// drain events
				}
				// getNativeSessionId BEFORE stopSession — stopSession removes the session entry
				const nativeSessionId = adapter.getNativeSessionId?.(handle);
				await adapter.stopSession(handle);
				const ctx = codexTurnContext(nativeSessionId, path.join(sandboxPath, ".codex-owner"));
				expect(ctx, "codex recorded no turn context").toBeDefined();
				expect(ctx?.model).toBe("gpt-5.6-luna");
				expect(ctx?.effort, `codex ran at ${ctx?.effort}, not the requested ${effort}`).toBe(
					effort,
				);
				seen.push(ctx?.effort as string);
			} finally {
				await sandbox.cleanup();
			}
		}
		expect(seen[0]).not.toBe(seen[1]);
	}, 300_000);
});

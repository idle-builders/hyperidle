/**
 * Smart session retry: scope-based pause and resume — real CLI adapter path.
 *
 * Uses real DB, real CliHarnessAdapter, and a fake `claude` binary on PATH
 * in a per-test temp dir. Exercises the full provisioner → crash → classify →
 * scope-pause → probe → clear flow without any fake adapter seam.
 *
 * Test A: account scope pause
 *   First run crashes with the real "not logged in" error. A second agent
 *   queued after the scope is established must be blocked. Exactly one notice
 *   fires. After the probe succeeds both agents finish without a chat note.
 *
 * Test B: run scope retries 3 times then posts one chat note.
 *   Binary always crashes with a unique (PID-based) error — never same-error-twice.
 *
 * Test C: same error twice → note fires after attempt 2 (not attempt 3).
 *   Binary always crashes with the exact same error message.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import type { RunFailedPermanentlyEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import type { CliAdapterConfig } from "@hyperidle/harness-registry";
import { CliHarnessAdapter } from "@hyperidle/harness-registry";
import { agentRunConfig, agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
} from "../services/run-orchestration-composition.js";

// Real error text from harness-errors/claude.ts fixture — the `result` field from the
// stdout JSON event the production binary emits with --output-format stream-json --verbose.
const CLAUDE_NOT_LOGGED_IN = "Not logged in · Please run /login";

// Error used for same-error-twice test: same text every invocation.
const SAME_RUN_ERROR = "unknown crash: internal error (always the same)";

const TEAM = "team-scope-pause-cli";

const tempDirs: string[] = [];
afterEach(() => {
	for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
	vi.unstubAllEnvs();
});

/** Create a temp dir, track for cleanup, and return the path. */
function mktemp(prefix: string): string {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
	tempDirs.push(dir);
	return dir;
}

/** Write an executable shell script to <binDir>/claude and chmod +x. */
function writeFakeClaude(binDir: string, scriptBody: string): string {
	const scriptPath = path.join(binDir, "claude");
	fs.writeFileSync(scriptPath, `#!/bin/sh\n${scriptBody}\n`);
	fs.chmodSync(scriptPath, 0o755);
	return scriptPath;
}

/**
 * Minimal CliAdapterConfig that exercises the full CLI adapter path
 * without requiring production args (fake binary ignores all args).
 */
const TEST_CLAUDE_CONFIG: CliAdapterConfig = {
	binary: "claude",
	args: [],
	envMap: {},
	eventFormat: "ndjson",
	envAllowlist: ["PATH", "HOME"],
	returnEnforcementChannel: "settings-claude",
	eventDialect: "claude-stream-json",
	stdinDelivery: "json-stream",
};

/** Build ProvisionSessionDeps with a real CliHarnessAdapter backed by the fake binary. */
function buildCliDeps(runnerDb: RunnerDb, eventBus: EventBus): ProvisionSessionDeps {
	const adapter = new CliHarnessAdapter(TEST_CLAUDE_CONFIG);
	return {
		db: runnerDb,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "fake-claude",
				adapter,
				meta: {
					name: "Claude Code (test)",
					type: "claude-code",
					modelProviders: [],
					maxConcurrent: 5,
				},
			}),
			release: () => {},
			describeSelectFailure: () => "test pool selected nothing",
			isAtCapacity: () => false,
		},
		workspace: {
			spawn: async () => {
				const dir = mktemp("scope-pause-cli-");
				// Real adapter spawns the binary with cwd = sandboxPath.
				// Ensure the dir exists (mktemp guarantees this) and return it.
				return { sandboxId: path.basename(dir), path: dir };
			},
			exec: async () => ({ stdout: "", stderr: "", exitCode: 0 }),
			adopt: async (dir: string) => ({ sandboxId: "sb-adopted", path: dir }),
			destroy: async () => {},
		},
	} as unknown as ProvisionSessionDeps;
}

function startRuntime(
	runnerDb: RunnerDb,
	eventBus: EventBus,
	onAccountTrouble?: (agentId: string, reason: string) => void,
) {
	const composition = buildRunOrchestrationComposition({
		harnessRuntime: {
			enforcementRegistry: {
				register: vi.fn(),
				get: vi.fn(),
				incrementForce: vi.fn(),
				unregister: vi.fn(),
			},
			createReturnGate: vi.fn(() => ({ observe: () => {}, returned: false })),
			evaluateReturn: vi.fn(() => "returned"),
			provisionReturnHook: vi.fn(async () => {}),
			writeCliMcpConfig: vi.fn(),
			writePluginStdioMcpEntries: vi.fn(),
			openMcpBridge: vi.fn(async () => ({ token: "t", url: "u" })),
			closeMcpBridge: vi.fn(async () => {}),
		} as never,
		returnStatusTool: { forRegistry: vi.fn(() => ({ name: "return_status" })) } as never,
		onAccountTrouble,
	});
	const base = composition.runtimeDeps(runnerDb, eventBus);
	return composition.startRuntime(
		composition.runtimeDeps(runnerDb, eventBus, {
			runtime: buildCliDeps(runnerDb, eventBus),
			composition: {
				...base.composition,
				writeback: { db: runnerDb, document: {} as never },
			},
		}),
	);
}

async function seedAgent(
	serverDb: HyperIdleDb,
	runnerDb: RunnerDb,
	agentId: string,
): Promise<void> {
	await serverDb.insert(users).values({
		id: agentId,
		kind: "ai",
		name: agentId,
		role: "builder",
		status: "active",
		createdAt: new Date().toISOString(),
	});
	await serverDb.insert(userTeams).values({ userId: agentId, teamId: TEAM });
	// harnessType must match the adapter's meta.type for account scope keying.
	await runnerDb
		.insert(agentRunConfig)
		.values({ agentUserId: agentId, harnessType: "claude-code" });
}

async function seedRequest(runnerDb: RunnerDb, id: string, agentId: string, createdAt: string) {
	await runnerDb.insert(agentSessionRequests).values({
		id,
		sourceKind: "subscription",
		sourceId: `cli-fire-${id}`,
		streamId: `subscription:cli-fire-${id}`,
		agentId,
		teamId: TEAM,
		promptMode: "subscription",
		idempotencyKey: id,
		sourceCorrelationJson: JSON.stringify({ subscriptionId: `sub-${id}`, teamId: TEAM }),
		payloadJson: JSON.stringify({
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM },
		}),
		status: "pending",
		createdAt,
		updatedAt: createdAt,
	});
}

async function requestRow(runnerDb: RunnerDb, id: string) {
	const [row] = await runnerDb
		.select()
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, id));
	return row;
}

describe("scope-based pause and retry — real CLI adapter", () => {
	test("A: account scope: second agent blocked, one notice, both complete", async ({
		db,
		runnerDb,
	}) => {
		vi.useFakeTimers();
		try {
			const binDir = mktemp("fake-claude-bin-");
			const homeDir = mktemp("fake-claude-home-");

			// Fail on first invocation (creates flag), succeed on subsequent (flag exists).
			// Production flags: signed-out error arrives as stdout JSON, not stderr text.
			writeFakeClaude(
				binDir,
				`FLAG="$HOME/.fake-claude-fail-once"
if [ -f "$FLAG" ]; then
  exit 0
else
  touch "$FLAG"
  echo '{"type":"result","subtype":"success","is_error":true,"result":"${CLAUDE_NOT_LOGGED_IN}"}'
  exit 1
fi`,
			);

			vi.stubEnv("PATH", `${binDir}${path.delimiter}${process.env.PATH ?? ""}`);
			vi.stubEnv("HOME", homeDir);

			await db.insert(teams).values({
				id: TEAM,
				name: "Scope Pause CLI",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "cli-agent-a");
			await seedAgent(db, runnerDb, "cli-agent-b");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));
			const noticeSpy = vi.fn();

			// Seed agent A only; B is seeded AFTER the scope is established.
			await seedRequest(runnerDb, "cli-req-a", "cli-agent-a", "2026-01-01T00:00:01.000Z");

			const runtime = await startRuntime(runnerDb, eventBus, noticeSpy);
			try {
				// Wait for agent A to crash and the account notice to fire.
				await vi.waitFor(
					async () => {
						expect(noticeSpy).toHaveBeenCalledOnce();
					},
					{ timeout: 10_000 },
				);
				expect(noticeSpy.mock.calls[0]?.[1]).toContain("Not logged in");

				// Now seed agent B — scope is established, so it will be blocked.
				await seedRequest(runnerDb, "cli-req-b", "cli-agent-b", "2026-01-01T00:00:02.000Z");

				// Advance one poll cycle (1 s) to trigger wake() and attempt to drain B.
				await vi.advanceTimersByTimeAsync(1_100);

				// B must still be pending: blocked by the paused account scope.
				const rowBBlocked = await requestRow(runnerDb, "cli-req-b");
				expect(rowBBlocked?.status).toBe("pending");

				// No chat note for account failures.
				expect(permanentlyFailed).toHaveLength(0);

				// No second notice across subsequent cycles.
				expect(noticeSpy).toHaveBeenCalledOnce();

				// Advance past first backoff (30 s) + a poll cycle so the probe runs.
				await vi.advanceTimersByTimeAsync(31_000);

				// Probe (re-queued agent A) succeeds → scope cleared → B runs.
				// Give real time for the binaries to execute (waitFor).
				await vi.waitFor(
					async () => {
						const rowBFinal = await requestRow(runnerDb, "cli-req-b");
						expect(rowBFinal?.status).not.toBe("pending");
					},
					{ timeout: 10_000 },
				);

				// No chat note throughout.
				expect(permanentlyFailed).toHaveLength(0);
				// Still exactly one notice.
				expect(noticeSpy).toHaveBeenCalledOnce();
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});

	test("B: run scope: retries 3 times then posts one chat note", async ({ db, runnerDb }) => {
		vi.useFakeTimers();
		try {
			const binDir = mktemp("fake-claude-bin-");
			const homeDir = mktemp("fake-claude-home-");

			// Always crash with a unique error (PID-based) so same-error-twice never fires.
			writeFakeClaude(binDir, `echo "unknown crash: pid=$$" >&2\nexit 1`);

			vi.stubEnv("PATH", `${binDir}${path.delimiter}${process.env.PATH ?? ""}`);
			vi.stubEnv("HOME", homeDir);

			await db.insert(teams).values({
				id: TEAM,
				name: "Scope Pause CLI",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "cli-run-agent");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			await seedRequest(runnerDb, "cli-req-run", "cli-run-agent", "2026-01-01T00:00:01.000Z");

			const runtime = await startRuntime(runnerDb, eventBus);
			try {
				// startRuntime returns when the binary starts, not when it finishes.
				// Wait for the row to reach "completed" — transitionAgentRunLifecycle
				// sets it after the binary crashes and runSession resolves.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "cli-req-run");
						return row?.status === "completed";
					},
					{ timeout: 10_000 },
				);
				expect(permanentlyFailed).toHaveLength(0);

				// Advance 1 s at a time so each step yields to the event loop, interleaving
				// real binary I/O and the void session_ended handler (which inserts retry rows)
				// with fake time advancement.  The void handler sets retryAfter = Date.now() +
				// backoff using faked time — advancing in small steps ensures we always catch up
				// rather than overshooting by a fixed jump.

				// Phase 1: attempt 1 runs (30 s backoff) and fails.
				let attempt1Terminal = false;
				for (let i = 0; i < 200 && !attempt1Terminal; i++) {
					await vi.advanceTimersByTimeAsync(1_000);
					const rows = await runnerDb
						.select()
						.from(agentSessionRequests)
						.where(eq(agentSessionRequests.agentId, "cli-run-agent"));
					attempt1Terminal = rows.some((r) => r.attemptCount === 1 && r.status === "completed");
				}
				expect(attempt1Terminal).toBe(true);
				expect(permanentlyFailed).toHaveLength(0);

				// Phase 2: attempt 2 runs (120 s backoff) and permanently fails.
				for (let i = 0; i < 300 && permanentlyFailed.length === 0; i++) {
					await vi.advanceTimersByTimeAsync(1_000);
				}
				expect(permanentlyFailed).toHaveLength(1);
				expect(permanentlyFailed[0]?.agentId).toBe("cli-run-agent");
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});

	test("C: same error twice: note fires after 2nd attempt, not 3rd", async ({ db, runnerDb }) => {
		vi.useFakeTimers();
		try {
			const binDir = mktemp("fake-claude-bin-");
			const homeDir = mktemp("fake-claude-home-");

			// Always crash with the EXACT same error — triggers same-error-twice on attempt 1.
			writeFakeClaude(binDir, `echo "${SAME_RUN_ERROR}" >&2\nexit 1`);

			vi.stubEnv("PATH", `${binDir}${path.delimiter}${process.env.PATH ?? ""}`);
			vi.stubEnv("HOME", homeDir);

			await db.insert(teams).values({
				id: TEAM,
				name: "Scope Pause CLI",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "cli-same-err-agent");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			await seedRequest(runnerDb, "cli-req-same", "cli-same-err-agent", "2026-01-01T00:00:01.000Z");

			const runtime = await startRuntime(runnerDb, eventBus);
			try {
				// startRuntime returns when the binary starts, not when it finishes.
				// Wait for the row to reach "completed" after the binary crashes.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "cli-req-same");
						return row?.status === "completed";
					},
					{ timeout: 10_000 },
				);
				// Not yet permanently failed — same-error-twice check requires a second attempt.
				expect(permanentlyFailed).toHaveLength(0);

				// Advance 1 s at a time: attempt 1 runs (30 s backoff) → same error detected →
				// permanently failed immediately, without a 3rd attempt.
				// The DB query inside the loop yields to the OS I/O event loop so the
				// child process exit event can fire (same pattern as test B phase 1).
				for (let i = 0; i < 200 && permanentlyFailed.length === 0; i++) {
					await vi.advanceTimersByTimeAsync(1_000);
					await runnerDb
						.select()
						.from(agentSessionRequests)
						.where(eq(agentSessionRequests.agentId, "cli-same-err-agent"));
				}
				expect(permanentlyFailed).toHaveLength(1);
				expect(permanentlyFailed[0]?.agentId).toBe("cli-same-err-agent");

				// Confirm no attempt 2 row (same-error-twice stopped retrying after attempt 1).
				const allRows = await runnerDb
					.select()
					.from(agentSessionRequests)
					.where(eq(agentSessionRequests.agentId, "cli-same-err-agent"));
				expect(allRows.every((r) => r.attemptCount < 2)).toBe(true);
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});
});

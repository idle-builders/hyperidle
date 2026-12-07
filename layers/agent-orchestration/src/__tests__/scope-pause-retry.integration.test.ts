/**
 * Smart session retry: scope-based pause and resume.
 *
 * Uses real DB and the real composition root; only the execution adapters
 * (harness pool, workspace) are stand-ins so no harness binary is needed.
 *
 * Test A: account scope pause
 *   An agent run crashes with the real "not logged in" error text. A second
 *   agent on the same harness+account should NOT start while the account scope
 *   is paused. Exactly one desktop notice fires. After the scope expires both
 *   agents run. No chat note is posted for account failures.
 *
 * Test B: run-scoped failure retries three times then posts one chat note.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import type { RunFailedPermanentlyEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import { agentRunConfig, agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
	type SessionReportInput,
} from "../services/run-orchestration-composition.js";

// Real error text captured from the claude harness binary (claude.ts harness-errors fixture).
const CLAUDE_NOT_LOGGED_IN = "Not logged in · Please run /login";

const TEAM = "team-scope-pause";

const sandboxDirs: string[] = [];
afterEach(() => {
	for (const dir of sandboxDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function makeAdapter(config: { failTimes: number }) {
	let failsLeft = config.failTimes;
	return {
		startSession: async (c: { sessionId: string }) => ({ sessionId: c.sessionId }),
		streamEvents: () => ({
			async *[Symbol.asyncIterator]() {
				if (failsLeft > 0) {
					failsLeft--;
					yield {
						type: "error" as const,
						message: CLAUDE_NOT_LOGGED_IN,
						code: "CliStderr",
					};
				}
			},
		}),
		stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
}

function makeRunFailThenSucceedAdapter(failTimes: number) {
	let callCount = 0;
	return {
		startSession: async (c: { sessionId: string }) => ({ sessionId: c.sessionId }),
		streamEvents: () => ({
			async *[Symbol.asyncIterator]() {
				const n = callCount++;
				if (n < failTimes) {
					yield {
						type: "error" as const,
						message: `runner crashed attempt ${n}`,
						code: "CliStderr",
					};
				}
			},
		}),
		stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
}

function makeUniqueErrorAdapter() {
	let call = 0;
	return {
		startSession: async (c: { sessionId: string }) => ({ sessionId: c.sessionId }),
		streamEvents: () => ({
			async *[Symbol.asyncIterator]() {
				// Unique error per invocation so same-error-twice never fires.
				yield {
					type: "error" as const,
					message: `unknown crash: run #${++call}`,
					code: "CliStderr",
				};
			},
		}),
		stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
}

function buildDeps(db: RunnerDb, eventBus: EventBus, adapter: unknown): ProvisionSessionDeps {
	return {
		db,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "fake-adapter",
				adapter,
				meta: { name: "Fake", modelProviders: [], maxConcurrent: 5 },
			}),
			release: () => {},
			describeSelectFailure: () => "test pool selected nothing",
			isAtCapacity: () => false,
		},
		workspace: {
			spawn: async () => {
				const dir = fs.mkdtempSync(path.join(os.tmpdir(), "scope-pause-"));
				sandboxDirs.push(dir);
				return { sandboxId: path.basename(dir), path: dir };
			},
			exec: async () => ({ stdout: "", stderr: "", exitCode: 0 }),
			adopt: async (dir: string) => ({ sandboxId: "sb-adopted", path: dir }),
			destroy: async () => {},
		},
	} as unknown as ProvisionSessionDeps;
}

function startRuntime(
	db: RunnerDb,
	eventBus: EventBus,
	adapter: unknown,
	onAccountTrouble?: (agentId: string, reason: string) => void,
	reportSession?: (input: SessionReportInput) => Promise<void>,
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
		reportSession,
	});
	const base = composition.runtimeDeps(db, eventBus);
	return composition.startRuntime(
		composition.runtimeDeps(db, eventBus, {
			runtime: buildDeps(db, eventBus, adapter),
			composition: {
				...base.composition,
				writeback: { db, document: {} as never },
			},
		}),
	);
}

async function seedAgent(
	serverDb: HyperIdleDb,
	runnerDb: RunnerDb,
	agentId: string,
	harnessType: string,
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
	await runnerDb.insert(agentRunConfig).values({ agentUserId: agentId, harnessType });
}

async function seedRequest(
	db: RunnerDb,
	id: string,
	agentId: string,
	createdAt: string,
): Promise<void> {
	await db.insert(agentSessionRequests).values({
		id,
		sourceKind: "subscription",
		sourceId: `fire-${id}`,
		streamId: `subscription:fire-${id}`,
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

async function requestRow(db: RunnerDb, id: string) {
	const [row] = await db.select().from(agentSessionRequests).where(eq(agentSessionRequests.id, id));
	return row;
}

describe("scope-based pause and retry", () => {
	test("retries a recorded first failure and gives up after the same error twice", async ({
		runnerDb,
		eventBus,
	}) => {
		const agentId = "agent-repeated-error";
		const requestId = "req-repeated-error";
		const sourceId = `fire-${requestId}`;
		const errorMessage = "unexpected runner crash";
		const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
		eventBus.on("run_failed_permanently", (event) => permanentlyFailed.push(event));

		function recordFailure(id: string) {
			return runnerDb
				.update(agentSessionRequests)
				.set({ status: "failed", errorMessage })
				.where(eq(agentSessionRequests.id, id));
		}

		function emitFailure(id: string) {
			const sessionId = `session-${id}`;
			eventBus.emit({
				type: "session_ended",
				streamId: sessionId,
				sessionId,
				agentId,
				taskId: null,
				requestId: id,
				sourceKind: "subscription",
				sourceId,
				outcome: "crashed",
				errorMessage,
				timestamp: Date.now(),
			});
		}

		await seedRequest(runnerDb, requestId, agentId, new Date().toISOString());
		await recordFailure(requestId);
		const runtime = await startRuntime(runnerDb, eventBus, undefined);
		try {
			emitFailure(requestId);

			const retry = await vi.waitFor(async () => {
				expect(permanentlyFailed).toHaveLength(0);
				const [row] = await runnerDb
					.select()
					.from(agentSessionRequests)
					.where(eq(agentSessionRequests.attemptCount, 1));
				if (!row) throw new Error("retry was not queued");
				return row;
			});
			expect(retry).toMatchObject({
				sourceId,
				status: "pending",
				errorMessage: null,
				previousError: errorMessage,
			});

			await recordFailure(retry.id);
			emitFailure(retry.id);
			await vi.waitFor(() => expect(permanentlyFailed).toHaveLength(1));
			expect(permanentlyFailed[0]).toMatchObject({ sourceId, agentId });
			const attempts = await runnerDb
				.select()
				.from(agentSessionRequests)
				.where(eq(agentSessionRequests.sourceId, sourceId));
			expect(attempts).toHaveLength(2);
		} finally {
			await runtime.dispose();
		}
	});

	test("account scope pause: second agent blocked, one notice, no chat note, both resume", async ({
		db,
		runnerDb,
	}) => {
		vi.useFakeTimers();
		try {
			await db.insert(teams).values({
				id: TEAM,
				name: "Scope Pause",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "agent-scope-a", "claude");
			await seedAgent(db, runnerDb, "agent-scope-b", "claude");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			const noticeSpy = vi.fn();

			// First call fails (account error); subsequent succeed.
			const adapter = makeAdapter({ failTimes: 1 });

			// A's request arrives first; drain picks it up before B's.
			await seedRequest(runnerDb, "req-scope-a", "agent-scope-a", "2026-01-01T00:00:01.000Z");
			await seedRequest(runnerDb, "req-scope-b", "agent-scope-b", "2026-01-01T00:00:02.000Z");

			const runtime = await startRuntime(runnerDb, eventBus, adapter, noticeSpy);
			try {
				// The initial wake() drains both. req-scope-a crashes; the IIFE
				// pauses the account scope before the drain loop reaches req-scope-b,
				// because pauseScope runs synchronously once readAgentRunConfig
				// resolves, which happens before the drain's own readAgentRunConfig
				// for req-scope-b (FIFO PGlite queue).

				// Wait (real time) for the account notice to be sent.
				await vi.waitFor(
					async () => {
						expect(noticeSpy).toHaveBeenCalledOnce();
					},
					{ timeout: 5_000 },
				);
				expect(noticeSpy.mock.calls[0]?.[1]).toContain("Not logged in");

				// req-scope-b must still be pending: blocked by the paused scope.
				const rowB = await requestRow(runnerDb, "req-scope-b");
				expect(rowB?.status).toBe("pending");
				expect(rowB?.sessionId).toBeNull();

				// No chat note for account failures.
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past the first backoff (30 s) so scope expires and
				// the 1-s poll re-drains.
				await vi.advanceTimersByTimeAsync(31_000);

				// req-scope-b should now be admitted and completed (adapter succeeds
				// on second call; failsLeft is already 0).
				const rowB2 = await requestRow(runnerDb, "req-scope-b");
				expect(rowB2?.status).not.toBe("pending");
				expect(rowB2?.sessionId).toEqual(expect.any(String));

				// Still no chat note.
				expect(permanentlyFailed).toHaveLength(0);
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});

	test("run scope: retries 3 times then posts one chat note", async ({ db, runnerDb }) => {
		vi.useFakeTimers();
		try {
			await db.insert(teams).values({
				id: TEAM,
				name: "Scope Pause",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "agent-run-scope", "claude");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			// Unknown crash → "run" kind → retries up to 3 total attempts.
			const adapter = makeUniqueErrorAdapter();

			await seedRequest(runnerDb, "req-run-scope", "agent-run-scope", "2026-01-01T00:00:01.000Z");

			const runtime = await startRuntime(runnerDb, eventBus, adapter);
			try {
				// Attempt 0 runs and fails.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "req-run-scope");
						return row?.status === "completed";
					},
					{ timeout: 5_000 },
				);
				// Not yet permanently failed — still below RUN_GIVE_UP_AFTER.
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past first backoff (30 s) → attempt 1.
				await vi.advanceTimersByTimeAsync(31_000);

				// Second retry (attempt 1) runs; the runtime re-queues attempt 2.
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past second backoff (120 s) → attempt 2.
				await vi.advanceTimersByTimeAsync(2 * 60_000 + 1_000);

				// After the 3rd run (attempt 2 == RUN_GIVE_UP_AFTER) the runtime
				// emits run_failed_permanently.
				expect(permanentlyFailed).toHaveLength(1);
				expect(permanentlyFailed[0]?.agentId).toBe("agent-run-scope");
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});
});

describe("one server session per run", () => {
	test("fail twice then succeed → all reports share one sessionId, final ended completed", async ({
		db,
		runnerDb,
	}) => {
		vi.useFakeTimers();
		try {
			await db.insert(teams).values({
				id: TEAM,
				name: "One Session",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "agent-one-session-a", "claude");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			const reports: SessionReportInput[] = [];
			// Fails 2 times with run-kind errors (different messages), then succeeds.
			const adapter = makeRunFailThenSucceedAdapter(2);

			await seedRequest(
				runnerDb,
				"req-one-session-a",
				"agent-one-session-a",
				"2026-01-01T00:00:01.000Z",
			);

			const runtime = await startRuntime(runnerDb, eventBus, adapter, undefined, async (input) => {
				reports.push(input);
			});
			try {
				// Attempt 0 runs and fails; request row becomes terminal.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "req-one-session-a");
						return row?.status === "completed";
					},
					{ timeout: 5_000 },
				);
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past first backoff (30 s) → attempt 1 runs and fails.
				await vi.advanceTimersByTimeAsync(31_000);
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past second backoff (120 s) → attempt 2 runs and succeeds.
				await vi.advanceTimersByTimeAsync(2 * 60_000 + 1_000);

				// Wait for the final ended-completed report.
				await vi.waitFor(
					() => {
						expect(reports.some((r) => r.state === "ended" && r.outcome === "completed")).toBe(
							true,
						);
					},
					{ timeout: 5_000 },
				);

				// All reports must share the same sessionId (the first attempt's runner session UUID).
				const ids = reports.map((r) => r.sessionId).filter(Boolean);
				expect(ids.length).toBeGreaterThan(0);
				const firstId = ids[0];
				for (const id of ids) {
					expect(id).toBe(firstId);
				}

				// Exactly one ended-completed.
				const endedCompleted = reports.filter(
					(r) => r.state === "ended" && r.outcome === "completed",
				);
				expect(endedCompleted).toHaveLength(1);

				// No permanent failure.
				expect(permanentlyFailed).toHaveLength(0);
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});

	test("give up after retries → all reports share one sessionId, final ended failed, one note", async ({
		db,
		runnerDb,
	}) => {
		vi.useFakeTimers();
		try {
			await db.insert(teams).values({
				id: TEAM,
				name: "One Session",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "agent-one-session-b", "claude");

			const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
			const eventBus = new EventBus();
			eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));

			const reports: SessionReportInput[] = [];
			// Always fails with unique run-kind errors.
			const adapter = makeUniqueErrorAdapter();

			await seedRequest(
				runnerDb,
				"req-one-session-b",
				"agent-one-session-b",
				"2026-01-01T00:00:01.000Z",
			);

			const runtime = await startRuntime(runnerDb, eventBus, adapter, undefined, async (input) => {
				reports.push(input);
			});
			try {
				// Attempt 0 runs and fails.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "req-one-session-b");
						return row?.status === "completed";
					},
					{ timeout: 5_000 },
				);
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past first backoff → attempt 1.
				await vi.advanceTimersByTimeAsync(31_000);
				expect(permanentlyFailed).toHaveLength(0);

				// Advance past second backoff → attempt 2 (give-up).
				await vi.advanceTimersByTimeAsync(2 * 60_000 + 1_000);

				// Wait for the give-up event and final ended-failed report.
				await vi.waitFor(
					() => {
						expect(permanentlyFailed).toHaveLength(1);
					},
					{ timeout: 5_000 },
				);
				await vi.waitFor(
					() => {
						expect(reports.some((r) => r.state === "ended" && r.outcome === "failed")).toBe(true);
					},
					{ timeout: 5_000 },
				);

				// All reports must share one sessionId.
				const ids = reports.map((r) => r.sessionId).filter(Boolean);
				expect(ids.length).toBeGreaterThan(0);
				const firstId = ids[0];
				for (const id of ids) {
					expect(id).toBe(firstId);
				}

				// Exactly one ended-failed report (the give-up path in start-runtime.ts).
				const endedFailed = reports.filter((r) => r.state === "ended" && r.outcome === "failed");
				expect(endedFailed).toHaveLength(1);

				// Exactly one chat note.
				expect(permanentlyFailed).toHaveLength(1);
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});

	test("account pause over backoffs → all reports share one sessionId", async ({
		db,
		runnerDb,
	}) => {
		vi.useFakeTimers();
		try {
			await db.insert(teams).values({
				id: TEAM,
				name: "One Session",
				createdAt: new Date().toISOString(),
			});
			await seedAgent(db, runnerDb, "agent-one-session-c", "claude");

			const eventBus = new EventBus();
			const reports: SessionReportInput[] = [];
			// Account error once, then succeeds.
			const adapter = makeAdapter({ failTimes: 1 });

			await seedRequest(
				runnerDb,
				"req-one-session-c",
				"agent-one-session-c",
				"2026-01-01T00:00:01.000Z",
			);

			const runtime = await startRuntime(runnerDb, eventBus, adapter, undefined, async (input) => {
				reports.push(input);
			});
			try {
				// Attempt 0 fails with account error; scope paused 30 s.
				await vi.waitFor(
					async () => {
						const row = await requestRow(runnerDb, "req-one-session-c");
						return row?.status === "completed";
					},
					{ timeout: 5_000 },
				);

				// Advance past account backoff → attempt 1 succeeds.
				await vi.advanceTimersByTimeAsync(31_000);

				// Wait for ended-completed on attempt 1.
				await vi.waitFor(
					() => {
						expect(reports.some((r) => r.state === "ended" && r.outcome === "completed")).toBe(
							true,
						);
					},
					{ timeout: 5_000 },
				);

				// All reports must share one sessionId.
				const ids = reports.map((r) => r.sessionId).filter(Boolean);
				expect(ids.length).toBeGreaterThan(0);
				const firstId = ids[0];
				for (const id of ids) {
					expect(id).toBe(firstId);
				}
			} finally {
				await runtime.dispose();
			}
		} finally {
			vi.useRealTimers();
		}
	});
});

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import type { EventBus, RunFailedPermanentlyEvent } from "@hyperidle/event-bus";
import { AdapterPool } from "@hyperidle/harness-registry";
import { agentRunConfig, agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
	type SessionReportInput,
} from "../services/run-orchestration-composition.js";

const TEAM = "team-pool-cap";

const sandboxDirs: string[] = [];
afterEach(() => {
	vi.useRealTimers();
	for (const dir of sandboxDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function buildDeps(
	db: RunnerDb,
	eventBus: EventBus,
	waitForCompletion: (sandboxPath: string) => Promise<void>,
	maxConcurrent: number,
): ProvisionSessionDeps {
	const pool = new AdapterPool();
	const completionGates = new Map<string, Promise<void>>();
	pool.register(
		"test-adapter",
		{
			startSession: async ({ sessionId, sandboxPath }) => {
				completionGates.set(sessionId, waitForCompletion(sandboxPath));
				return { sessionId };
			},
			streamEvents: async function* ({ sessionId }) {
				await completionGates.get(sessionId);
				yield { type: "completion", text: "Done" };
			},
			stopSession: async () => ({
				outcome: "completed" as const,
				tokenUsage: { byTier: {} },
			}),
			getCapabilities: () => ({
				preCompactionTrigger: false,
				subAgents: false,
				modelProviders: ["anthropic"],
				mcpSupport: false,
				returnEnforcement: "none" as const,
			}),
		},
		{ name: "Fake Adapter", type: "claude-code", modelProviders: ["anthropic"], maxConcurrent },
	);
	return {
		db,
		eventBus,
		adapterPool: pool,
	};
}

function startRuntime(
	db: RunnerDb,
	eventBus: EventBus,
	waitForCompletion: (sandboxPath: string) => Promise<void>,
	maxConcurrent = 2,
	provisionReturnHook = async (_input: { sandboxPath: string }) => {},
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
			provisionReturnHook,
			writeCliMcpConfig: vi.fn(),
			writePluginStdioMcpEntries: vi.fn(),
			openMcpBridge: vi.fn(async () => ({ token: "t", url: "u" })),
			closeMcpBridge: vi.fn(async () => {}),
		} as never,
		returnStatusTool: { forRegistry: vi.fn(() => ({ name: "return_status" })) } as never,
		reportSession,
	});
	const base = composition.runtimeDeps(db, eventBus);
	return composition.startRuntime(
		composition.runtimeDeps(db, eventBus, {
			runtime: buildDeps(db, eventBus, waitForCompletion, maxConcurrent),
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
	id: string,
	harnessType: "claude-code" | null = "claude-code",
): Promise<string> {
	await serverDb.insert(users).values({
		id,
		kind: "ai",
		name: id,
		role: "builder",
		status: "active",
		createdAt: new Date().toISOString(),
	});
	await serverDb.insert(userTeams).values({ userId: id, teamId: TEAM });
	const spacePath = fs.mkdtempSync(path.join(os.tmpdir(), "pool-cap-"));
	sandboxDirs.push(spacePath);
	await runnerDb.insert(agentRunConfig).values({ agentUserId: id, harnessType, spacePath });
	return spacePath;
}

async function seedRequest(
	db: RunnerDb,
	id: string,
	agentId: string,
	createdAt: string,
): Promise<void> {
	await db.insert(agentSessionRequests).values({
		id,
		sourceKind: "assistant",
		sourceId: `pool-cap-${id}`,
		streamId: `thread:pool-cap-${id}`,
		agentId,
		teamId: TEAM,
		userId: "sender",
		promptMode: "conversation",
		idempotencyKey: id,
		sourceCorrelationJson: JSON.stringify({
			threadId: `pool-cap-${id}`,
			messageId: id,
			userId: "sender",
			agentId,
		}),
		payloadJson: JSON.stringify({
			callingThreadId: `pool-cap-${id}`,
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

function completionGate() {
	let resolve!: () => void;
	const promise = new Promise<void>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}

describe("pool at capacity", () => {
	test.for([
		{ selection: "pinned harness", harnessType: "claude-code" },
		{ selection: "automatic selection", harnessType: null },
	] as const)(
		"each released slot admits one waiting run with $selection on the third run",
		async ({ harnessType }, { db, runnerDb, eventBus }) => {
			vi.useFakeTimers();
			try {
				await db
					.insert(teams)
					.values({ id: TEAM, name: "Pool Cap", createdAt: new Date().toISOString() });
				await seedAgent(db, runnerDb, "cap-alice");
				await seedAgent(db, runnerDb, "cap-bob");
				await seedAgent(db, runnerDb, "cap-carol", harnessType);
				await seedAgent(db, runnerDb, "cap-dave");

				await seedRequest(runnerDb, "req-alice", "cap-alice", "2026-01-01T00:00:01.000Z");
				await seedRequest(runnerDb, "req-bob", "cap-bob", "2026-01-01T00:00:02.000Z");
				await seedRequest(runnerDb, "req-carol", "cap-carol", "2026-01-01T00:00:03.000Z");
				await seedRequest(runnerDb, "req-dave", "cap-dave", "2026-01-01T00:00:04.000Z");

				const alice = completionGate();
				const others = completionGate();

				const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
				eventBus.on("run_failed_permanently", (e) => permanentlyFailed.push(e));
				const admissionFailures: string[] = [];
				eventBus.on("agent_run_admission_failed", (e) => admissionFailures.push(e.streamId));
				const queued: string[] = [];
				eventBus.on("session_request_queued", (e) => queued.push(e.streamId));

				const runtime = await startRuntime(runnerDb, eventBus, (sandboxPath) =>
					path.basename(sandboxPath) === "pool-cap-req-alice" ? alice.promise : others.promise,
				);
				try {
					expect((await requestRow(runnerDb, "req-alice"))?.status).toBe("running");
					expect((await requestRow(runnerDb, "req-bob"))?.status).toBe("running");
					const carolNow = await requestRow(runnerDb, "req-carol");
					expect(carolNow?.status).toBe("pending");
					expect(carolNow?.claimToken).toBeNull();
					expect(queued).toContain("thread:pool-cap-req-carol");
					expect(queued).toContain("thread:pool-cap-req-dave");
					expect(permanentlyFailed).toHaveLength(0);

					queued.length = 0;
					alice.resolve();
					await vi.waitFor(
						async () => {
							expect((await requestRow(runnerDb, "req-alice"))?.status).toBe("completed");
							expect((await requestRow(runnerDb, "req-carol"))?.status).toBe("running");
							expect(queued).toContain("thread:pool-cap-req-dave");
						},
						{ timeout: 10_000 },
					);
					expect((await requestRow(runnerDb, "req-bob"))?.status).toBe("running");
					expect((await requestRow(runnerDb, "req-dave"))?.status).toBe("pending");

					others.resolve();
					await vi.waitFor(
						async () => {
							expect((await requestRow(runnerDb, "req-alice"))?.status).toBe("completed");
							expect((await requestRow(runnerDb, "req-bob"))?.status).toBe("completed");
							expect((await requestRow(runnerDb, "req-carol"))?.status).toBe("completed");
							expect((await requestRow(runnerDb, "req-dave"))?.status).toBe("completed");
						},
						{ timeout: 10_000 },
					);

					expect(permanentlyFailed).toHaveLength(0);
					expect(admissionFailures).toHaveLength(0);
				} finally {
					alice.resolve();
					others.resolve();
					await runtime.dispose();
				}
			} finally {
				vi.useRealTimers();
			}
		},
	);

	test("setup errors before harness start release the only slot", async ({
		db,
		runnerDb,
		eventBus,
	}) => {
		await db
			.insert(teams)
			.values({ id: TEAM, name: "Pool Cap", createdAt: new Date().toISOString() });
		const space = await seedAgent(db, runnerDb, "cap-alice");
		const file = path.join(space, "file");
		fs.writeFileSync(file, "");
		await runnerDb
			.update(agentRunConfig)
			.set({ spacePath: file })
			.where(eq(agentRunConfig.agentUserId, "cap-alice"));
		await seedAgent(db, runnerDb, "cap-bob");
		await seedAgent(db, runnerDb, "cap-carol");
		await seedRequest(runnerDb, "req-alice", "cap-alice", "2026-01-01T00:00:01.000Z");
		await seedRequest(runnerDb, "req-bob", "cap-bob", "2026-01-01T00:00:02.000Z");
		await seedRequest(runnerDb, "req-carol", "cap-carol", "2026-01-01T00:00:03.000Z");

		const runtime = await startRuntime(
			runnerDb,
			eventBus,
			() => Promise.resolve(),
			1,
			async ({ sandboxPath }) => {
				if (path.basename(sandboxPath) === "pool-cap-req-bob") throw new Error("Hook setup failed");
			},
		);
		try {
			await vi.waitFor(async () => {
				expect((await requestRow(runnerDb, "req-carol"))?.status).toBe("completed");
			});
			expect((await requestRow(runnerDb, "req-alice"))?.status).toBe("failed");
			expect((await requestRow(runnerDb, "req-bob"))?.errorMessage).toBe("Hook setup failed");
		} finally {
			await runtime.dispose();
		}
	});
});

test("a failed running report frees the slot before the harness starts", async ({
	db,
	runnerDb,
	eventBus,
}) => {
	await db
		.insert(teams)
		.values({ id: TEAM, name: "Pool Cap", createdAt: new Date().toISOString() });
	await seedAgent(db, runnerDb, "cap-alice");
	await seedRequest(runnerDb, "req-alice", "cap-alice", "2026-01-01T00:00:01.000Z");
	await seedRequest(runnerDb, "req-bob", "cap-alice", "2026-01-01T00:00:02.000Z");

	let firstRunningReport = true;
	const runtime = await startRuntime(
		runnerDb,
		eventBus,
		() => Promise.resolve(),
		1,
		undefined,
		async ({ state }) => {
			if (state === "running" && firstRunningReport) {
				firstRunningReport = false;
				throw new Error("Running report failed");
			}
		},
	);
	try {
		expect((await requestRow(runnerDb, "req-alice"))?.errorMessage).toBe("Running report failed");
		await vi.waitFor(async () => {
			expect((await requestRow(runnerDb, "req-bob"))?.status).toBe("completed");
		});
	} finally {
		await runtime.dispose();
	}
});

/**
 * An agent busy in one working folder must not hold up work for other agents, and its next run
 * in that folder waits until the folder is free.
 * Stops at the pre-start hook because queue admission is the behavior under test.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import type { EventBus } from "@hyperidle/event-bus";
import type { RuntimeDeps } from "@hyperidle/run-orchestration";
import {
	agentRunConfig,
	agentSessionRequests,
	type RunnerDb,
	sessions,
} from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
} from "../services/run-orchestration-composition.js";

type BeforeHarnessStart = NonNullable<RuntimeDeps["runtime"]>["onBeforeHarnessStart"];

const BUSY = "agent-busy";
const IDLE = "agent-idle";
const TEAM = "team-drain";

const sandboxDirs: string[] = [];
afterEach(() => {
	for (const dir of sandboxDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function buildDeps(
	db: RunnerDb,
	eventBus: EventBus,
	onBeforeHarnessStart: BeforeHarnessStart,
	startSession: () => never,
): ProvisionSessionDeps {
	const unexpectedExecution = () => {
		throw new Error("This test stops before agent execution");
	};
	return {
		db,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "unused-adapter",
				adapter: {
					startSession,
					streamEvents: unexpectedExecution,
					stopSession: unexpectedExecution,
					getCapabilities: () => ({
						preCompactionTrigger: false,
						subAgents: false,
						modelProviders: [],
						mcpSupport: false,
						returnEnforcement: "none",
					}),
				},
				meta: { name: "Fake", modelProviders: [], maxConcurrent: 5 },
			}),
			release: () => {},
			describeSelectFailure: () => "test pool selected nothing",
			isAtCapacity: () => false,
		},
		onBeforeHarnessStart,
		workspace: {
			spawn: async () => {
				const dir = fs.mkdtempSync(path.join(os.tmpdir(), "concurrency-drain-"));
				sandboxDirs.push(dir);
				return { sandboxId: path.basename(dir), path: dir };
			},
			exec: async () => ({ stdout: "", stderr: "", exitCode: 0 }),
			adopt: async (dir: string) => ({ sandboxId: "sb-adopted", path: dir }),
			destroy: async () => {},
		},
	} as unknown as ProvisionSessionDeps;
}

function startRuntime(runtime: ProvisionSessionDeps) {
	const { db, eventBus } = runtime;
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
	});
	const base = composition.runtimeDeps(db, eventBus);
	return composition.startRuntime(
		composition.runtimeDeps(db, eventBus, {
			runtime,
			composition: {
				...base.composition,
				writeback: { db, document: {} as never },
			},
		}),
	);
}

async function seedAgent(serverDb: HyperIdleDb, id: string): Promise<void> {
	await serverDb.insert(users).values({
		id,
		kind: "ai",
		name: id,
		role: "builder",
		status: "active",
		createdAt: new Date().toISOString(),
	});
	await serverDb.insert(userTeams).values({ userId: id, teamId: TEAM });
}

async function seedRequest(
	db: RunnerDb,
	id: string,
	agentId: string,
	status: "pending" | "running",
	createdAt: string,
	subscriptionId = `sub-${id}`,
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
		sourceCorrelationJson: JSON.stringify({ subscriptionId, teamId: TEAM }),
		payloadJson: JSON.stringify({
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM },
		}),
		status,
		...(status === "running" ? { sessionId: `session-${id}` } : {}),
		createdAt,
		updatedAt: createdAt,
	});
}

async function requestRow(db: RunnerDb, id: string) {
	const [row] = await db.select().from(agentSessionRequests).where(eq(agentSessionRequests.id, id));
	return row;
}

describe("drain with one agent busy in a folder", () => {
	test("a request for another agent is admitted, and the one for the busy folder runs once it frees", async ({
		db,
		runnerDb,
		eventBus,
	}) => {
		await db.insert(teams).values({ id: TEAM, name: "Drain", createdAt: new Date().toISOString() });
		await seedAgent(db, BUSY);
		await seedAgent(db, IDLE);
		const beforeStart = vi.fn<NonNullable<BeforeHarnessStart>>(() => "abort");
		const startSession = vi.fn(() => {
			throw new Error("Agent execution must stay outside the queue test");
		});
		const runtime = await startRuntime(buildDeps(runnerDb, eventBus, beforeStart, startSession));
		try {
			// The busy agent's folder for one subscription is taken by a run already in flight.
			const space = fs.mkdtempSync(path.join(os.tmpdir(), "concurrency-drain-space-"));
			sandboxDirs.push(space);
			await runnerDb.insert(agentRunConfig).values({ agentUserId: BUSY, spacePath: space });
			await seedRequest(
				runnerDb,
				"busy-running",
				BUSY,
				"running",
				"2026-10-01T00:00:00.000Z",
				"sub-shared",
			);
			await runnerDb.insert(sessions).values({
				id: "session-busy-running",
				requestId: "busy-running",
				agentId: BUSY,
				modelTier: "workhorse",
				startedAt: "2026-10-01T00:00:00.000Z",
				state: "active",
				sandboxSnapshot: path.join(space, "subscriptions", "sub-shared"),
			});
			// Oldest pending first: the busy agent's request for the same folder sits ahead of the idle one's.
			await seedRequest(
				runnerDb,
				"busy-waiting",
				BUSY,
				"pending",
				"2026-10-01T00:00:01.000Z",
				"sub-shared",
			);
			await seedRequest(runnerDb, "idle-new", IDLE, "pending", "2026-10-01T00:00:02.000Z");

			// A request carries a session id only once admission let it run.
			await vi.waitFor(
				async () =>
					expect(beforeStart).toHaveBeenCalledWith(
						expect.objectContaining({
							sessionId: (await requestRow(runnerDb, "idle-new"))?.sessionId,
						}),
					),
				{ timeout: 5_000, interval: 100 },
			);
			expect(await requestRow(runnerDb, "busy-waiting")).toMatchObject({
				status: "pending",
				sessionId: null,
			});

			await runnerDb
				.update(sessions)
				.set({ state: "done", outcome: "completed", endedAt: new Date().toISOString() })
				.where(eq(sessions.id, "session-busy-running"));
			await vi.waitFor(
				async () =>
					expect(beforeStart).toHaveBeenCalledWith(
						expect.objectContaining({
							sessionId: (await requestRow(runnerDb, "busy-waiting"))?.sessionId,
						}),
					),
				{ timeout: 5_000, interval: 100 },
			);
		} finally {
			await runtime.dispose();
		}
		expect(startSession).not.toHaveBeenCalled();
	});
});

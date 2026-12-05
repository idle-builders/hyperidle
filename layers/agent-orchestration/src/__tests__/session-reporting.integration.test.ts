/**
 * Runner reports session lifecycle to the server via the sessionReporter port.
 *
 * Goes through the REAL composition root (`buildRunOrchestrationComposition`)
 * with a captured reporter — proves the wiring, not the door protocol.
 * Reporter calls must arrive in order: queued → running → ended.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
	type SessionReportInput,
} from "../services/run-orchestration-composition.js";

const TEAM_ID = "team-report";
const AGENT_ID = "agent-report";
const TASK_ID = "task-report";
const REQUEST_ID = "request-report";
const NOW = "2026-12-04T10:00:00.000Z";

const sandboxDirs: string[] = [];

// Fresh agent-spaces dir per test: prevents cross-file slot exhaustion when other
// tests in the same worker have already taken the base "agent" directory.
beforeEach(() => {
	const spacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "hi-spaces-reporting-"));
	sandboxDirs.push(spacesDir);
	vi.stubEnv("HYPERIDLE_SPACES_DIR", spacesDir);
});

afterEach(() => {
	vi.unstubAllEnvs();
	for (const dir of sandboxDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

async function seed(db: HyperIdleDb, runnerDb: RunnerDb): Promise<void> {
	await db.insert(teams).values({ id: TEAM_ID, name: "Report Team", createdAt: NOW });
	await db.insert(users).values({
		id: AGENT_ID,
		kind: "ai",
		name: "Report Agent",
		role: "builder",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId: AGENT_ID, teamId: TEAM_ID });
	await runnerDb.insert(agentSessionRequests).values({
		id: REQUEST_ID,
		sourceKind: "task",
		sourceId: TASK_ID,
		streamId: `task:${TASK_ID}`,
		agentId: AGENT_ID,
		teamId: TEAM_ID,
		taskId: TASK_ID,
		promptMode: "task",
		idempotencyKey: REQUEST_ID,
		sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: TEAM_ID }),
		payloadJson: JSON.stringify({
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
		}),
		status: "pending",
		createdAt: NOW,
		updatedAt: NOW,
	});
}

function buildDeps(runnerDb: RunnerDb, eventBus: EventBus): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "fake-adapter",
				adapter: {
					startSession: async (config: { sessionId: string }) => ({
						sessionId: config.sessionId,
					}),
					streamEvents: () => ({ async *[Symbol.asyncIterator]() {} }),
					stopSession: async () => ({ outcome: "completed", tokenUsage: { byTier: {} } }),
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
		},
		workspace: {
			spawn: async () => {
				const dir = fs.mkdtempSync(path.join(os.tmpdir(), "session-report-"));
				sandboxDirs.push(dir);
				return { sandboxId: path.basename(dir), path: dir };
			},
			exec: async () => ({ stdout: "", stderr: "", exitCode: 0 }),
			adopt: async (dir: string) => ({ sandboxId: "sb-adopted", path: dir }),
			destroy: async () => {},
		},
	} as unknown as ProvisionSessionDeps;
}

function buildComposition(reportSession?: (input: SessionReportInput) => Promise<void>) {
	return buildRunOrchestrationComposition({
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
		...(reportSession ? { reportSession } : {}),
	});
}

describe("session reporting via sessionReporter port", () => {
	test("queued→running→ended(completed) on a successful run", async ({ db, runnerDb }) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const reports: SessionReportInput[] = [];

		const composition = buildComposition(async (input) => {
			reports.push(input);
		});

		const [request] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, REQUEST_ID));
		expect(request).toBeDefined();

		await composition.runSession(buildDeps(runnerDb, eventBus), {
			mode: "durable",
			request: request!,
		});

		const states = reports.map((r) => r.state);
		expect(states).toContain("queued");
		expect(states).toContain("running");
		const ended = reports.find((r) => r.state === "ended");
		expect(ended).toBeDefined();
		expect(ended?.outcome).toBe("completed");
		// queued must come before running must come before ended
		const qi = states.indexOf("queued");
		const ri = states.indexOf("running");
		const ei = states.indexOf("ended");
		expect(qi).toBeLessThan(ri);
		expect(ri).toBeLessThan(ei);
	});

	test("ended(failed) is reported on a run that fails at admission", async ({ db, runnerDb }) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const reports: SessionReportInput[] = [];

		const composition = buildComposition(async (input) => {
			reports.push(input);
		});

		const [request] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, REQUEST_ID));
		expect(request).toBeDefined();

		// Use an empty adapter pool so admission fails
		const failDeps = {
			...buildDeps(runnerDb, eventBus),
			adapterPool: {
				select: () => null,
				release: () => {},
				describeSelectFailure: () => "no adapters",
			},
		} as unknown as ProvisionSessionDeps;

		await expect(
			composition.runSession(failDeps, {
				mode: "durable",
				request: request!,
			}),
		).rejects.toThrow();

		const ended = reports.find((r) => r.state === "ended");
		expect(ended?.outcome).toBe("failed");
	});

	test("tokensJson is non-null when harness emits token_usage events but stopSession has no metrics", async ({
		db,
		runnerDb,
	}) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const reports: SessionReportInput[] = [];

		const composition = buildComposition(async (input) => {
			reports.push(input);
		});

		const [request] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, REQUEST_ID));
		expect(request).toBeDefined();

		// Harness yields a token_usage event but stopSession returns no metrics.
		const tokenDeps: ProvisionSessionDeps = {
			...buildDeps(runnerDb, eventBus),
			adapterPool: {
				select: () => ({
					id: "fake-token-adapter",
					adapter: {
						startSession: async (config: { sessionId: string }) => ({
							sessionId: config.sessionId,
						}),
						streamEvents: () => ({
							async *[Symbol.asyncIterator]() {
								yield {
									type: "token_usage" as const,
									inputTokens: 150,
									outputTokens: 50,
									tier: "workhorse" as const,
								};
							},
						}),
						stopSession: async () => ({ outcome: "completed", tokenUsage: { byTier: {} } }),
						getCapabilities: () => ({
							preCompactionTrigger: false,
							subAgents: false,
							modelProviders: [],
							mcpSupport: false,
							returnEnforcement: "none",
						}),
					},
					meta: { name: "FakeToken", modelProviders: [], maxConcurrent: 5 },
				}),
				release: () => {},
				describeSelectFailure: () => "test pool selected nothing",
			},
		} as unknown as ProvisionSessionDeps;

		await composition.runSession(tokenDeps, {
			mode: "durable",
			request: request!,
		});

		const ended = reports.find((r) => r.state === "ended");
		expect(ended, "a report with state=ended must exist").toBeDefined();
		expect(ended?.tokensJson).not.toBeNull();
		if (ended?.tokensJson) {
			const tokens = JSON.parse(ended.tokensJson) as { input: number; output: number };
			expect(tokens.input).toBe(150);
			expect(tokens.output).toBe(50);
		}
	});

	test("no reporter: session runs without error when reportSession is absent", async ({
		db,
		runnerDb,
	}) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const composition = buildComposition(); // no reporter

		const [request] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, REQUEST_ID));
		expect(request).toBeDefined();

		// Should complete without error even without a reporter
		await composition.runSession(buildDeps(runnerDb, eventBus), {
			mode: "durable",
			request: request!,
		});

		const [row] = await runnerDb.select().from(sessions).where(eq(sessions.requestId, REQUEST_ID));
		expect(row?.state).toBe("done");
	});
});

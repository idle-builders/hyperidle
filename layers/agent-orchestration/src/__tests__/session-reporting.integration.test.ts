/**
 * Runner reports session lifecycle to the server via the sessionReporter port.
 * Covers: admission failure reporting and RUNTIME_LOST recovery at boot.
 */

import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import type { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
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

async function seed(db: HyperIdleDb, runnerDb: RunnerDb, callingThreadId?: string): Promise<void> {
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
			callingThreadId,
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
			select: () => null,
			release: () => {},
			describeSelectFailure: () => "no adapters",
			isAtCapacity: () => false,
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
	test.for([
		{ callingThreadId: "thread-report", expectedThreadId: "thread-report" },
		{ callingThreadId: undefined, expectedThreadId: null },
	])(
		"failed admission reports the calling thread ($expectedThreadId)",
		async ({ callingThreadId, expectedThreadId }, { db, runnerDb, eventBus }) => {
			await seed(db, runnerDb, callingThreadId);
			const reports: SessionReportInput[] = [];
			const composition = buildComposition(async (input) => {
				reports.push(input);
			});

			const [request] = await runnerDb
				.select()
				.from(agentSessionRequests)
				.where(eq(agentSessionRequests.id, REQUEST_ID));
			if (!request) throw new Error("Request was not seeded");
			await expect(
				composition.runSession(buildDeps(runnerDb, eventBus), { mode: "durable", request }),
			).rejects.toThrow("no adapters");

			expect(reports).toEqual([
				expect.objectContaining({
					state: "queued",
					threadId: expectedThreadId,
					sessionId: expect.any(String),
				}),
				expect.objectContaining({
					state: "ended",
					outcome: "failed",
					threadId: expectedThreadId,
					sessionId: reports[0]?.sessionId,
				}),
			]);
		},
	);
});

describe("RUNTIME_LOST session at boot is reported ended to the server", () => {
	const RECOVERY_AGENT = "agent-recovery";
	const RECOVERY_TASK = "task-recovery";
	const RECOVERY_REQ = "request-recovery";
	const RECOVERY_SESSION = "session-recovery";
	const RECOVERY_NOW = "2026-12-05T10:00:00.000Z";

	test("running request at boot gets reported as ended/failed", async ({
		db,
		runnerDb,
		eventBus,
	}) => {
		// Seed the agent in the main DB
		await db
			.insert(teams)
			.values({ id: "team-recovery", name: "Recovery Team", createdAt: RECOVERY_NOW });
		await db.insert(users).values({
			id: RECOVERY_AGENT,
			kind: "ai",
			name: "Recovery Agent",
			role: "builder",
			status: "active",
			createdAt: RECOVERY_NOW,
		});
		await db.insert(userTeams).values({ userId: RECOVERY_AGENT, teamId: "team-recovery" });

		// Seed a "running" session request (as if an app crash left it in this state)
		await runnerDb.insert(agentSessionRequests).values({
			id: RECOVERY_REQ,
			sourceKind: "task",
			sourceId: RECOVERY_TASK,
			streamId: `task:${RECOVERY_TASK}`,
			agentId: RECOVERY_AGENT,
			teamId: "team-recovery",
			taskId: RECOVERY_TASK,
			promptMode: "task",
			idempotencyKey: RECOVERY_REQ,
			sourceCorrelationJson: JSON.stringify({ taskId: RECOVERY_TASK, teamId: "team-recovery" }),
			payloadJson: JSON.stringify({
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: "team-recovery" },
			}),
			status: "running",
			sessionId: RECOVERY_SESSION,
			createdAt: RECOVERY_NOW,
			updatedAt: RECOVERY_NOW,
		});

		// Seed the matching active session row
		await runnerDb.insert(sessions).values({
			id: RECOVERY_SESSION,
			agentId: RECOVERY_AGENT,
			taskId: RECOVERY_TASK,
			requestId: RECOVERY_REQ,
			sourceKind: "task",
			sourceId: RECOVERY_TASK,
			modelTier: "workhorse",
			startedAt: RECOVERY_NOW,
			state: "active",
		});
		await runnerDb.insert(sessions).values({
			id: "session-interrupted-during-admission",
			agentId: RECOVERY_AGENT,
			taskId: RECOVERY_TASK,
			modelTier: "workhorse",
			startedAt: RECOVERY_NOW,
			state: "active",
			sandboxSnapshot: "/spaces/recovery/tasks/task-recovery",
		});

		const reports: SessionReportInput[] = [];

		const composition = buildComposition(async (input) => {
			reports.push(input);
		});

		// composition.startRuntime calls recoverRunningRequests at boot before returning.
		// Provide writeback to satisfy assertStartable (no sessions will run, so it won't be called).
		const noopDocument = {
			editDocument: vi.fn(async () => ({ ok: false as const, problems: [] })),
			searchDocuments: vi.fn(async () => ({ ok: false as const, problems: [] })),
		};
		const runtime = await composition.startRuntime({
			db: runnerDb,
			eventBus,
			composition: {
				// composition.startRuntime fills context+provisioner from its own contextPorts;
				// only writeback is needed here to pass assertStartable.
				writeback: { db: runnerDb, document: noopDocument },
			},
		} as never);
		await runtime.dispose();

		const ended = reports.find((r) => r.state === "ended" && r.sessionId === RECOVERY_SESSION);
		expect(ended, "RUNTIME_LOST session must be reported ended to the server").toBeDefined();
		expect(ended?.outcome).toBe("failed");
		expect(ended?.failureReason).toBeTruthy();
		const [interrupted] = await runnerDb
			.select()
			.from(sessions)
			.where(eq(sessions.id, "session-interrupted-during-admission"));
		expect(interrupted?.state).toBe("crashed");
	});
});

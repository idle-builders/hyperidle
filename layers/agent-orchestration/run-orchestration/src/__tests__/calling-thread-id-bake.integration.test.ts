/**
 * `consumeAgentSessionRequest`'s `parseBakedCallingThreadId` parses
 * `callingThreadId` off the drained request's `payloadJson` (the same
 * generic pass-through column `transcript`/`modelId`/`contextBundle`/
 * `agentConfig` already ride) and forwards it onto
 * `provisionParams.callingThreadId` — a JSON.parse of the already-drained
 * payload, zero orchestration -> core read.
 */
import { type HyperIdleDb, tasks, teams, threads, users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { SessionReportInput } from "../contracts.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

async function seedTaskFixture(db: HyperIdleDb): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(teams).values({ id: "team-1", name: "Team", createdAt: now });
	await db.insert(users).values({
		id: "agent-1",
		kind: "ai",
		name: "Agent",
		role: "builder",
		status: "active",
		createdAt: now,
	});
	await db.insert(threads).values({
		id: "thr-bet-1",
		hostKind: "team",
		hostId: "team-1",
		initiatorId: "agent-1",
		participants: "[]",
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: "bet-1",
		threadId: "thr-bet-1",
		parentTaskId: null,
		teamId: "team-1",
		title: "Bet",
		description: "Bet",
		state: "in_progress",
		createdAt: now,
		updatedAt: now,
	});
	await db.insert(threads).values({
		id: "thr-task-1",
		hostKind: "team",
		hostId: "team-1",
		initiatorId: "agent-1",
		participants: "[]",
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: "task-1",
		threadId: "thr-task-1",
		parentTaskId: "bet-1",
		teamId: "team-1",
		title: "Task",
		state: "accepted",
		ownerAgentId: "agent-1",
		createdAt: now,
		updatedAt: now,
	});
}

async function createRequestForTest(
	runnerDb: RunnerDb,
	opts: { idempotencyKey: string; payloadJson?: string },
) {
	const now = new Date().toISOString();
	const [row] = await runnerDb
		.insert(agentSessionRequests)
		.values({
			id: `test-request-${opts.idempotencyKey}`,
			sourceKind: "task",
			sourceId: "task-1",
			streamId: "task:task-1",
			taskId: "task-1",
			agentId: "agent-1",
			teamId: "team-1",
			promptMode: "task",
			payloadJson: opts.payloadJson ?? null,
			idempotencyKey: opts.idempotencyKey,
			sourceCorrelationJson: JSON.stringify({ taskId: "task-1", teamId: "team-1" }),
			status: "pending",
			createdAt: now,
			updatedAt: now,
		})
		.returning();
	if (!row) throw new Error("Insert failed");
	return row;
}

describe("consumeAgentSessionRequest — callingThreadId bake", () => {
	test("parses callingThreadId off the drained request's payloadJson onto provisionParams", async ({
		db,
		runnerDb,
	}) => {
		await seedTaskFixture(db);

		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockImplementation(async (_deps, params) => ({
			sessionId: "session-calling-thread-1",
			sessionContext: { taskId: params.taskId },
		}));
		vi.mocked(ports.sessionProvisioner!.runSession).mockImplementation(async () => ({
			sessionId: "session-calling-thread-1",
			outcome: "completed",
			taskId: "task-1",
			forceReturnCount: 0,
		}));

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:calling-thread",
			payloadJson: JSON.stringify({ callingThreadId: "thread-calling-1" }),
		});

		await runSession(
			{
				db: runnerDb,
				eventBus: new EventBus(),
				ports,
			} as unknown as import("../contracts.js").RuntimeDeps,
			{ mode: "durable", request },
		);

		expect(ports.sessionProvisioner!.admitSession).toHaveBeenCalledWith(
			expect.any(Object),
			expect.objectContaining({ callingThreadId: "thread-calling-1" }),
		);
	});

	test("omits callingThreadId when the drained payload carries none (e.g. subscription_run)", async ({
		db,
		runnerDb,
	}) => {
		await seedTaskFixture(db);

		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockImplementation(async (_deps, params) => ({
			sessionId: "session-calling-thread-2",
			sessionContext: { taskId: params.taskId },
		}));
		vi.mocked(ports.sessionProvisioner!.runSession).mockImplementation(async () => ({
			sessionId: "session-calling-thread-2",
			outcome: "completed",
			taskId: "task-1",
			forceReturnCount: 0,
		}));

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:no-calling-thread",
		});

		await runSession(
			{
				db: runnerDb,
				eventBus: new EventBus(),
				ports,
			} as unknown as import("../contracts.js").RuntimeDeps,
			{ mode: "durable", request },
		);

		const [, params] = vi.mocked(ports.sessionProvisioner!.admitSession).mock.calls[0] ?? [];
		expect(params).toBeDefined();
		expect((params as { callingThreadId?: string }).callingThreadId).toBeUndefined();
	});
});

describe("consumeAgentSessionRequest — threadId on sessionReporter.report", () => {
	test("report receives callingThreadId as threadId for thread sessions", async ({
		db,
		runnerDb,
	}) => {
		await seedTaskFixture(db);

		const reportedInputs: SessionReportInput[] = [];
		const basePorts = buildTestPorts();
		const ports = Object.assign(basePorts, {
			sessionReporter: {
				report: async (input: SessionReportInput) => {
					reportedInputs.push(input);
				},
			},
		});
		vi.mocked(ports.sessionProvisioner!.admitSession).mockImplementation(async (_deps, params) => ({
			sessionId: "session-reporter-thread-1",
			sessionContext: { taskId: params.taskId },
		}));
		vi.mocked(ports.sessionProvisioner!.runSession).mockImplementation(async () => ({
			sessionId: "session-reporter-thread-1",
			outcome: "completed",
			taskId: "task-1",
			forceReturnCount: 0,
		}));

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:reporter-thread",
			payloadJson: JSON.stringify({ callingThreadId: "thread-reporter-1" }),
		});

		await runSession(
			{
				db: runnerDb,
				eventBus: new EventBus(),
				ports,
			} as unknown as import("../contracts.js").RuntimeDeps,
			{ mode: "durable", request },
		);

		const endedReport = reportedInputs.find((r) => r.state === "ended");
		expect(endedReport, "a report with state=ended must exist").toBeDefined();
		expect(endedReport?.threadId).toBe("thread-reporter-1");
	});

	test("report receives null threadId when payload carries no callingThreadId", async ({
		db,
		runnerDb,
	}) => {
		await seedTaskFixture(db);

		const reportedInputs: SessionReportInput[] = [];
		const basePorts2 = buildTestPorts();
		const ports = Object.assign(basePorts2, {
			sessionReporter: {
				report: async (input: SessionReportInput) => {
					reportedInputs.push(input);
				},
			},
		});
		vi.mocked(ports.sessionProvisioner!.admitSession).mockImplementation(async (_deps, params) => ({
			sessionId: "session-reporter-no-thread",
			sessionContext: { taskId: params.taskId },
		}));
		vi.mocked(ports.sessionProvisioner!.runSession).mockImplementation(async () => ({
			sessionId: "session-reporter-no-thread",
			outcome: "completed",
			taskId: "task-1",
			forceReturnCount: 0,
		}));

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:reporter-no-thread",
		});

		await runSession(
			{
				db: runnerDb,
				eventBus: new EventBus(),
				ports,
			} as unknown as import("../contracts.js").RuntimeDeps,
			{ mode: "durable", request },
		);

		const endedReport = reportedInputs.find((r) => r.state === "ended");
		expect(endedReport, "a report with state=ended must exist").toBeDefined();
		expect(endedReport?.threadId).toBeNull();
	});
});

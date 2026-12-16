import { tasks, teams, threads, users } from "@hyperidle/db";
import type { AgentSessionRequestInput } from "@hyperidle/domain-model";
import type { AgentRunAdmissionFailedEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { ConcurrencyLimitError, TargetAgentNotRunnableError } from "../errors.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

async function createRequestForTest(runnerDb: RunnerDb, request: AgentSessionRequestInput) {
	const now = new Date().toISOString();
	const [row] = await runnerDb
		.insert(agentSessionRequests)
		.values({
			id: `test-request-${request.idempotencyKey}`,
			sourceKind: request.sourceKind,
			sourceId: request.sourceId,
			streamId: request.streamId,
			agentId: request.agentId,
			userId: request.userId ?? null,
			promptMode: request.promptMode,
			payloadJson: request.payloadJson ?? null,
			idempotencyKey: request.idempotencyKey,
			teamId: request.teamId ?? null,
			taskId: request.taskId ?? null,
			sourceCorrelationJson: JSON.stringify(request.sourceCorrelation ?? {}),
			status: "pending",
			createdAt: now,
			updatedAt: now,
		})
		.returning();
	if (!row) throw new Error("Insert failed");
	return row;
}

describe("agent session runtime consumer", () => {
	test("a deactivated-agent provisioning failure reports back via agent_run_admission_failed", async ({
		db,
		runnerDb,
	}) => {
		const createdAt = new Date().toISOString();
		await db.insert(teams).values({ id: "team-race", name: "Team", createdAt });
		await db.insert(users).values({
			id: "agent-race",
			kind: "ai",
			name: "Agent",
			role: "builder",
			// Deactivated between the intent's emit-time bake and this provisioning attempt.
			status: "retired",
			createdAt,
		});
		await db.insert(threads).values({
			id: "thr-bet-race",
			hostKind: "team",
			hostId: "team-race",
			initiatorId: "agent-race",
			participants: "[]",
			lastActiveAt: createdAt,
			createdAt,
		});
		await db.insert(tasks).values({
			id: "bet-race",
			threadId: "thr-bet-race",
			parentTaskId: null,
			teamId: "team-race",
			title: "Bet",
			description: "Bet",
			state: "in_progress",
			createdAt: createdAt,
			updatedAt: createdAt,
		});
		await db.insert(threads).values({
			id: "thr-task-race",
			hostKind: "team",
			hostId: "team-race",
			initiatorId: "agent-race",
			participants: "[]",
			lastActiveAt: createdAt,
			createdAt,
		});
		await db.insert(tasks).values({
			id: "task-race",
			threadId: "thr-task-race",
			parentTaskId: "bet-race",
			teamId: "team-race",
			title: "Task",
			state: "accepted",
			ownerAgentId: "agent-race",
			createdAt,
			updatedAt: createdAt,
		});
		const request = await createRequestForTest(runnerDb, {
			sourceKind: "task",
			sourceId: "task-race",
			streamId: "task:task-race",
			taskId: "task-race",
			agentId: "agent-race",
			teamId: "team-race",
			promptMode: "task",
			idempotencyKey: "task:task-race:deactivated",
			sourceCorrelation: { taskId: "task-race", teamId: "team-race" },
		});

		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValue(
			new TargetAgentNotRunnableError("agent-race"),
		);
		const eventBus = new EventBus();
		const emitted: AgentRunAdmissionFailedEvent[] = [];
		eventBus.on("agent_run_admission_failed", (event) => emitted.push(event));

		await expect(
			runSession(
				{ db: runnerDb, eventBus, ports } as unknown as import("../contracts.js").RuntimeDeps,
				{
					mode: "durable",
					request,
				},
			),
		).rejects.toThrow();

		expect(emitted).toHaveLength(1);
		expect(emitted[0]).toMatchObject({
			type: "agent_run_admission_failed",
			streamId: "task:task-race",
			agentId: "agent-race",
			sourceKind: "task",
			sourceId: "task-race",
			failureCode: "TARGET_AGENT_NOT_RUNNABLE",
		});

		// Never proceeds with authority: no session/running request exists.
		const [stored] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, request.id));
		expect(stored?.status).toBe("failed");
		expect(stored?.sessionId).toBeNull();
	});

	test("ConcurrencyLimitError at admission ends the reserved session row", async ({
		db,
		runnerDb,
	}) => {
		const now = new Date().toISOString();
		await db.insert(users).values([
			{
				id: "agent-conc",
				kind: "ai",
				name: "Agent",
				role: "builder",
				status: "active",
				createdAt: now,
			},
			{
				id: "user-conc",
				kind: "human",
				name: "User",
				role: "founder",
				status: "active",
				createdAt: now,
			},
		]);
		const request = await createRequestForTest(runnerDb, {
			sourceKind: "assistant",
			sourceId: "conc-msg",
			streamId: "thread:conc-thread",
			agentId: "agent-conc",
			userId: "user-conc",
			promptMode: "conversation",
			idempotencyKey: "assistant:conc-msg",
			sourceCorrelation: {
				threadId: "conc-thread",
				messageId: "conc-msg",
				userId: "user-conc",
				agentId: "agent-conc",
			},
		});
		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValue(
			new ConcurrencyLimitError("agent-conc", "/spaces/agent-conc/tasks/t1"),
		);

		await expect(
			runSession(
				{
					db: runnerDb,
					eventBus: new EventBus(),
					ports,
				} as unknown as import("../contracts.js").RuntimeDeps,
				{
					mode: "durable",
					request,
				},
			),
		).rejects.toThrow("already has a live session");

		// The session row reserved before admission must not be left active.
		const activeSessions = await runnerDb
			.select()
			.from(sessions)
			.where(eq(sessions.requestId, request.id));
		const active = activeSessions.filter((s) => s.state === "active");
		expect(active).toHaveLength(0);

		// The request must be released back to pending so the drain can retry it.
		const [stored] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, request.id));
		expect(stored?.status).toBe("pending");
	});
});

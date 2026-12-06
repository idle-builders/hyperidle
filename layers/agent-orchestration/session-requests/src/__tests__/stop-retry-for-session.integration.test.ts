/**
 * stopRetryForSession — stop a session run that may already be on retry attempt N.
 *
 * Uses real DB; proofs are row state assertions.
 */

import { agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { stopRetryForSession } from "../index.js";

const NOW = "2026-12-06T10:00:00.000Z";
const AGENT_ID = "agent-stop-retry";
const SHARED_SESSION_ID = "session-attempt1-uuid";

async function seedRunning(db: RunnerDb, id: string, sessionId: string, serverSessionId?: string) {
	await db.insert(agentSessionRequests).values({
		id,
		sourceKind: "task",
		sourceId: "task-stop-retry",
		streamId: "task:task-stop-retry",
		agentId: AGENT_ID,
		idempotencyKey: id,
		sourceCorrelationJson: JSON.stringify({ taskId: "task-stop-retry", teamId: "team-stop-retry" }),
		payloadJson: null,
		promptMode: "task",
		status: "running",
		sessionId,
		serverSessionId,
		attemptCount: serverSessionId ? 1 : 0,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

async function seedPendingRetry(
	db: RunnerDb,
	id: string,
	serverSessionId: string,
	attemptCount: number,
) {
	await db.insert(agentSessionRequests).values({
		id,
		sourceKind: "task",
		sourceId: "task-stop-retry",
		streamId: "task:task-stop-retry",
		agentId: AGENT_ID,
		idempotencyKey: `${id}:retry:${attemptCount}`,
		sourceCorrelationJson: JSON.stringify({ taskId: "task-stop-retry", teamId: "team-stop-retry" }),
		payloadJson: null,
		promptMode: "task",
		status: "pending",
		serverSessionId,
		attemptCount,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

describe("stopRetryForSession", () => {
	test("cancels pending retry and marks running row with terminationReason", async ({
		runnerDb,
	}) => {
		await seedRunning(runnerDb, "req-attempt2", "local-retry-session", SHARED_SESSION_ID);
		await seedPendingRetry(runnerDb, "req-attempt3", SHARED_SESSION_ID, 2);

		const { runningRow } = await stopRetryForSession(runnerDb, AGENT_ID, SHARED_SESSION_ID, NOW);

		// Returns the running row so the caller can abort the in-flight harness
		expect(runningRow).toMatchObject({
			id: "req-attempt2",
			sessionId: "local-retry-session",
			terminationReason: "user_done",
		});

		// Pending retry is cancelled
		const [attempt3] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, "req-attempt3"));
		expect(attempt3?.status).toBe("cancelled");
	});

	test("handles no pending retries (only running row matched)", async ({ runnerDb }) => {
		await seedRunning(runnerDb, "req-only-running", SHARED_SESSION_ID);

		const { runningRow } = await stopRetryForSession(runnerDb, AGENT_ID, SHARED_SESSION_ID, NOW);

		// Returns the running row
		expect(runningRow?.id).toBe("req-only-running");

		const [row] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, "req-only-running"));
		expect(row?.terminationReason).toBe("user_done");
	});

	test("also matches via sessionId (first attempt whose sessionId IS the shared id)", async ({
		runnerDb,
	}) => {
		// Attempt 1: its sessionId == the shared server session ID (no serverSessionId column set)
		await runnerDb.insert(agentSessionRequests).values({
			id: "req-first-attempt",
			sourceKind: "task",
			sourceId: "task-stop-retry2",
			streamId: "task:task-stop-retry2",
			agentId: AGENT_ID,
			idempotencyKey: "req-first-attempt",
			sourceCorrelationJson: JSON.stringify({ taskId: "t2", teamId: "team-t2" }),
			payloadJson: null,
			promptMode: "task",
			status: "running",
			sessionId: "first-session-uuid",
			serverSessionId: null,
			attemptCount: 0,
			createdAt: NOW,
			updatedAt: NOW,
		});
		// Match by sessionId (not serverSessionId): pass sessionId as the serverSessionId arg
		const { runningRow } = await stopRetryForSession(runnerDb, AGENT_ID, "first-session-uuid", NOW);
		expect(runningRow?.id).toBe("req-first-attempt");
		const [row] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, "req-first-attempt"));
		expect(row?.terminationReason).toBe("user_done");
	});
});

/** Every retry of a run carries the first attempt's session, so all attempts report to one server session. */

import { agentSessionRequests } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { expect, test } from "../__testing__/test-fixtures.js";
import { requeueRun } from "../index.js";

test("each retry carries the first attempt's session id, not its own", async ({ runnerDb }) => {
	const now = new Date().toISOString();
	const [first] = await runnerDb
		.insert(agentSessionRequests)
		.values({
			id: "request-first",
			sourceKind: "task",
			sourceId: "task-retry",
			streamId: "task:task-retry",
			agentId: "agent-retry",
			idempotencyKey: "task:task-retry",
			sourceCorrelationJson: JSON.stringify({ taskId: "task-retry", teamId: "team-retry" }),
			promptMode: "task",
			status: "failed",
			sessionId: "session-attempt-1",
			createdAt: now,
			updatedAt: now,
		})
		.returning();
	if (!first) throw new Error("seed failed");

	const second = await requeueRun(runnerDb, first, { backoffMs: 0 });
	await runnerDb
		.update(agentSessionRequests)
		.set({ status: "failed", sessionId: "session-attempt-2" })
		.where(eq(agentSessionRequests.id, second.id));
	const secondFailed = { ...second, status: "failed" as const, sessionId: "session-attempt-2" };
	const third = await requeueRun(runnerDb, secondFailed, { backoffMs: 0 });

	expect([second, third].map((r) => [r.attemptCount, r.serverSessionId])).toEqual([
		[1, "session-attempt-1"],
		[2, "session-attempt-1"],
	]);
});

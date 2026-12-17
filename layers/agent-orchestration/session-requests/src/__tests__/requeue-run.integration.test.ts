import { agentSessionRequests } from "@hyperidle/runner-db";
import { eq, inArray } from "drizzle-orm";
import { expect, test } from "../__testing__/test-fixtures.js";
import { requeueRun } from "../service.js";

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
	const [secondFailed] = await runnerDb
		.update(agentSessionRequests)
		.set({ status: "failed", sessionId: "session-attempt-2" })
		.where(eq(agentSessionRequests.id, second.id))
		.returning();
	if (!secondFailed) throw new Error("Second attempt update failed");
	const third = await requeueRun(runnerDb, secondFailed, { backoffMs: 0 });

	const stored = await runnerDb
		.select({
			attemptCount: agentSessionRequests.attemptCount,
			serverSessionId: agentSessionRequests.serverSessionId,
		})
		.from(agentSessionRequests)
		.where(inArray(agentSessionRequests.id, [second.id, third.id]))
		.orderBy(agentSessionRequests.attemptCount);
	expect(stored).toEqual([
		{ attemptCount: 1, serverSessionId: "session-attempt-1" },
		{ attemptCount: 2, serverSessionId: "session-attempt-1" },
	]);
});

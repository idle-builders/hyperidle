import { agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

const stopAtAdmission = new Error("Stop at admission");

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
		eventBus,
		runnerDb,
	}) => {
		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValueOnce(stopAtAdmission);

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:calling-thread",
			payloadJson: JSON.stringify({ callingThreadId: "thread-calling-1" }),
		});

		await expect(
			runSession(
				{
					db: runnerDb,
					eventBus,
					ports,
				} as unknown as import("../contracts.js").RuntimeDeps,
				{ mode: "durable", request },
			),
		).rejects.toBe(stopAtAdmission);

		expect(ports.sessionProvisioner!.admitSession).toHaveBeenCalledWith(
			expect.any(Object),
			expect.objectContaining({ callingThreadId: "thread-calling-1" }),
		);
	});

	test("omits callingThreadId when the drained payload carries none (e.g. subscription_run)", async ({
		eventBus,
		runnerDb,
	}) => {
		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValueOnce(stopAtAdmission);

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:no-calling-thread",
		});

		await expect(
			runSession(
				{
					db: runnerDb,
					eventBus,
					ports,
				} as unknown as import("../contracts.js").RuntimeDeps,
				{ mode: "durable", request },
			),
		).rejects.toBe(stopAtAdmission);

		const [, params] = vi.mocked(ports.sessionProvisioner!.admitSession).mock.calls[0] ?? [];
		expect((params as { callingThreadId?: string }).callingThreadId).toBeUndefined();
	});
});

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

describe("consumeAgentSessionRequest — baked transcript mapping", () => {
	test("maps baked raw transcript rows to generic chat messages, keyed on the running agent's own id", async ({
		eventBus,
		runnerDb,
	}) => {
		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValueOnce(stopAtAdmission);

		const rawTranscript = [
			{
				senderId: "user-1",
				senderName: "Tess",
				payload: JSON.stringify({ text: "hello" }),
				type: "plain",
			},
			{ senderId: "agent-1", payload: JSON.stringify({ text: "hi there" }), type: "plain" },
			// A notice-typed row must be filtered out (no `text` reply content).
			{ senderId: "agent-1", payload: JSON.stringify({ notice: "system" }), type: "plain" },
			// A non-"plain" row must be filtered out.
			{ senderId: "user-1", payload: JSON.stringify({ text: "verdict" }), type: "verdict" },
		];

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:transcript",
			payloadJson: JSON.stringify({ transcript: rawTranscript }),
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
			expect.objectContaining({
				transcript: [
					{ role: "user", content: "Tess (@user-1): hello" },
					{ role: "assistant", content: "hi there" },
				],
			}),
		);
	});

	test("omits transcript when the drained payload carries none", async ({ eventBus, runnerDb }) => {
		const ports = buildTestPorts();
		vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValueOnce(stopAtAdmission);

		const request = await createRequestForTest(runnerDb, {
			idempotencyKey: "task:task-1:no-transcript",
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
		expect(params).toBeDefined();
		expect((params as { transcript?: unknown }).transcript).toBeUndefined();
	});
});

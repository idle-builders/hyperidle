import { agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { cancelPendingForTasks, findSessionRequest, renewClaim } from "@hyperidle/session-requests";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { RuntimeDeps } from "../contracts.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

const CLAIM_TOKEN = "claim-token-cancel-test";

async function insertClaimedRequest(runnerDb: RunnerDb, id: string, taskId: string) {
	const now = new Date().toISOString();
	const [row] = await runnerDb
		.insert(agentSessionRequests)
		.values({
			id,
			sourceKind: "task",
			sourceId: taskId,
			streamId: `task:${taskId}`,
			taskId,
			agentId: "agent-cancel-test",
			teamId: "team-cancel-test",
			promptMode: "task",
			idempotencyKey: id,
			sourceCorrelationJson: JSON.stringify({ taskId, teamId: "team-cancel-test" }),
			status: "claimed",
			claimToken: CLAIM_TOKEN,
			claimedBy: "agent-layer",
			claimedAt: now,
			claimExpiresAt: new Date(Date.now() + 30_000).toISOString(),
			createdAt: now,
			updatedAt: now,
		})
		.returning();
	if (!row) throw new Error("Insert failed");
	return row;
}

describe("Claimed request admission", () => {
	test.for(["before renewal", "after renewal"])(
		"logs a task hand-off at INFO %s",
		async (timing, { eventBus, runnerDb }) => {
			const infoSpy = vi.spyOn(console, "log").mockImplementation(() => undefined);
			const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
			const ports = buildTestPorts();
			const transitionSpy = vi.spyOn(ports.sessionLifecycle, "transitionAgentRunLifecycle");
			try {
				const request = await insertClaimedRequest(
					runnerDb,
					"request-cancel-custody",
					"task-cancel-custody",
				);
				const cancel = () =>
					cancelPendingForTasks(runnerDb, ["task-cancel-custody"], new Date().toISOString());
				if (timing === "before renewal") {
					await cancel();
				} else {
					vi.spyOn(ports.sessionRequests, "renewClaim").mockImplementationOnce(async (...args) => {
						const renewed = await renewClaim(...args);
						await cancel();
						return renewed;
					});
				}

				await expect(
					runSession({ db: runnerDb, eventBus, ports } as unknown as RuntimeDeps, {
						mode: "durable",
						request,
						completion: "admit",
					}),
				).rejects.toThrow(/Lost request custody/);

				expect(infoSpy).toHaveBeenCalledWith(
					expect.stringContaining(
						"INFO [run-orchestration.runtime] Run cancelled before admission",
					),
				);
				expect(errorSpy).not.toHaveBeenCalledWith(expect.stringContaining("Agent run failed"));
				expect(transitionSpy).not.toHaveBeenCalled();
				expect(
					await findSessionRequest(runnerDb, { by: "id", requestId: request.id }),
				).toMatchObject({ status: "cancelled" });
			} finally {
				transitionSpy.mockRestore();
				infoSpy.mockRestore();
				errorSpy.mockRestore();
			}
		},
	);

	test("still logs at error for a genuine admission failure", async ({ eventBus, runnerDb }) => {
		const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
		try {
			const request = await insertClaimedRequest(
				runnerDb,
				"request-genuine-failure",
				"task-genuine-failure",
			);

			const ports = buildTestPorts();
			const failure = new Error(`Lost request custody before admission: ${request.id}`);
			vi.mocked(ports.sessionProvisioner!.admitSession).mockRejectedValueOnce(failure);

			await expect(
				runSession({ db: runnerDb, eventBus, ports } as unknown as RuntimeDeps, {
					mode: "durable",
					request,
					completion: "admit",
				}),
			).rejects.toBe(failure);

			expect(errorSpy).toHaveBeenCalledWith(
				expect.stringContaining("ERROR [run-orchestration.runtime] Agent run failed"),
			);
			expect(await findSessionRequest(runnerDb, { by: "id", requestId: request.id })).toMatchObject(
				{ status: "failed" },
			);
		} finally {
			errorSpy.mockRestore();
		}
	});
});

import type { SessionEndedEvent } from "@hyperidle/event-bus";
import { runSession } from "@hyperidle/run-orchestration";
import { agentSessionRequests, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { buildRunOrchestrationComposition } from "../services/run-orchestration-composition.js";

const AGENT_ID = "agent-thrown-run";
const TASK_ID = "task-thrown-run";
const REQUEST_ID = "request-thrown-run";
const NOW = "2026-12-06T10:00:00.000Z";
const ERROR = "provisioner threw";

function buildComposition() {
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
	});
}

describe("thrown runSession error", () => {
	for (const localState of ["active", "already ended"]) {
		test(`emits one crashed session_ended when the local session is ${localState}`, async ({
			runnerDb,
			eventBus,
		}) => {
			const [request] = await runnerDb
				.insert(agentSessionRequests)
				.values({
					id: REQUEST_ID,
					sourceKind: "task",
					sourceId: TASK_ID,
					streamId: `task:${TASK_ID}`,
					agentId: AGENT_ID,
					taskId: TASK_ID,
					teamId: "team-thrown",
					idempotencyKey: REQUEST_ID,
					sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: "team-thrown" }),
					promptMode: "task",
					status: "pending",
					createdAt: NOW,
					updatedAt: NOW,
				})
				.returning();
			if (!request) throw new Error("request not seeded");

			const ended: SessionEndedEvent[] = [];
			eventBus.on("session_ended", (event) => ended.push(event));
			const deps = buildComposition().runtimeDeps(runnerDb, eventBus, {
				runtime: { db: runnerDb, eventBus },
			});
			if (!deps.ports) throw new Error("runtime ports not composed");

			const result = await runSession(
				{
					...deps,
					ports: {
						...deps.ports,
						sessionProvisioner: {
							async admitSession({ db }, bundle) {
								const [session] = await db
									.select()
									.from(sessions)
									.where(eq(sessions.requestId, request.id));
								if (!session) throw new Error("runtime did not reserve a session");
								const sessionContext = {
									sessionId: session.id,
									agentId: bundle.agentId,
									taskId: bundle.taskId,
									requestContext: bundle.requestContext,
									ingestion: { dispose() {} },
								};
								return { sessionId: session.id, sessionContext };
							},
							async runSession({ db }, _bundle, admitted) {
								if (localState === "already ended") {
									// The fallback needs to publish a crash when teardown cannot change the row.
									await db
										.update(sessions)
										.set({ state: "done", outcome: "completed", endedAt: NOW })
										.where(eq(sessions.id, admitted.sessionId));
								}
								throw new Error(ERROR);
							},
						},
					},
				},
				{ mode: "durable", request, completion: "admit" },
			);

			expect(result).toMatchObject({ mode: "admitted", sessionId: ended[0]?.sessionId });
			expect(ended).toEqual([
				expect.objectContaining({
					requestId: REQUEST_ID,
					agentId: AGENT_ID,
					outcome: "crashed",
					errorMessage: ERROR,
				}),
			]);
			const [failedRequest] = await runnerDb
				.select()
				.from(agentSessionRequests)
				.where(eq(agentSessionRequests.id, REQUEST_ID));
			expect(failedRequest).toMatchObject({ status: "failed", errorMessage: ERROR });
		});
	}
});

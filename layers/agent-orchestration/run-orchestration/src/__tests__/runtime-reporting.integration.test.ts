import { agentSessionRequests, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { RuntimeDeps, SessionReportInput } from "../contracts.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

test.for([
	{ attempt: "first attempt", serverSessionId: null },
	{ attempt: "retry", serverSessionId: "server-session-first-attempt" },
])(
	"a $attempt reports to its server session and cleans up if the running report fails",
	async ({ serverSessionId }, { runnerDb, eventBus }) => {
		const now = new Date().toISOString();
		const [request] = await runnerDb
			.insert(agentSessionRequests)
			.values({
				id: "request",
				sourceKind: "assistant",
				sourceId: "message",
				streamId: "thread:thread",
				agentId: "agent",
				userId: "user",
				promptMode: "conversation",
				idempotencyKey: "assistant:message",
				sourceCorrelationJson: JSON.stringify({
					threadId: "thread",
					messageId: "message",
					userId: "user",
					agentId: "agent",
				}),
				serverSessionId,
				status: "pending",
				createdAt: now,
				updatedAt: now,
			})
			.returning();
		if (!request) throw new Error("Request insert failed");
		const readReserved = () =>
			runnerDb.select().from(sessions).where(eq(sessions.requestId, request.id));
		const releaseSlot = vi.fn();
		const runAgent = vi.fn(() => {
			throw new Error("The agent started after its running report failed");
		});
		const reports: Array<Pick<SessionReportInput, "state" | "sessionId">> = [];
		const ports = {
			...buildTestPorts(),
			sessionProvisioner: {
				async admitSession() {
					const [reserved] = await readReserved();
					if (!reserved) throw new Error("Runtime did not reserve a session");
					return { sessionId: reserved.id, sessionContext: { taskId: null }, releaseSlot };
				},
				runSession: runAgent,
			},
			sessionReporter: {
				async report({ state, sessionId }: SessionReportInput) {
					reports.push({ state, sessionId });
					if (state === "running") throw new Error("server unreachable");
				},
			},
		};

		await expect(
			runSession({ db: runnerDb, eventBus, ports } as unknown as RuntimeDeps, {
				mode: "durable",
				request,
			}),
		).rejects.toThrow("server unreachable");

		const [reserved] = await readReserved();
		const reportedSessionId = serverSessionId ?? reserved?.id;
		expect(reports).toEqual([
			{ state: "queued", sessionId: reportedSessionId },
			{ state: "running", sessionId: reportedSessionId },
			{ state: "queued", sessionId: reportedSessionId },
		]);
		expect(reserved).toMatchObject({
			state: "crashed",
			outcome: "crashed",
			endedAt: expect.any(String),
		});
		expect(releaseSlot).toHaveBeenCalledOnce();
		expect(runAgent).not.toHaveBeenCalled();
	},
);

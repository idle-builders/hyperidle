/**
 * Retry logic: a session_ended event for a failed row queues a retry; the same
 * error twice stops retrying and emits run_failed_permanently.
 */

import type { EventBus, RunFailedPermanentlyEvent } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { buildRunOrchestrationComposition } from "../services/run-orchestration-composition.js";

const TEAM = "team-scope-pause";

function startRuntime(db: RunnerDb, eventBus: EventBus) {
	const composition = buildRunOrchestrationComposition({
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
	const base = composition.runtimeDeps(db, eventBus);
	return composition.startRuntime(
		composition.runtimeDeps(db, eventBus, {
			composition: {
				...base.composition,
				writeback: { db, document: {} as never },
			},
		}),
	);
}

async function seedRequest(
	db: RunnerDb,
	id: string,
	agentId: string,
	createdAt: string,
): Promise<void> {
	await db.insert(agentSessionRequests).values({
		id,
		sourceKind: "subscription",
		sourceId: `fire-${id}`,
		streamId: `subscription:fire-${id}`,
		agentId,
		teamId: TEAM,
		promptMode: "subscription",
		idempotencyKey: id,
		sourceCorrelationJson: JSON.stringify({ subscriptionId: `sub-${id}`, teamId: TEAM }),
		payloadJson: JSON.stringify({
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM },
		}),
		status: "pending",
		createdAt,
		updatedAt: createdAt,
	});
}

describe("scope-based pause and retry", () => {
	test("retries a recorded first failure and gives up after the same error twice", async ({
		runnerDb,
		eventBus,
	}) => {
		const agentId = "agent-repeated-error";
		const requestId = "req-repeated-error";
		const sourceId = `fire-${requestId}`;
		const errorMessage = "unexpected runner crash";
		const permanentlyFailed: RunFailedPermanentlyEvent[] = [];
		eventBus.on("run_failed_permanently", (event) => permanentlyFailed.push(event));

		function recordFailure(id: string) {
			return runnerDb
				.update(agentSessionRequests)
				.set({ status: "failed", errorMessage })
				.where(eq(agentSessionRequests.id, id));
		}

		function emitFailure(id: string) {
			const sessionId = `session-${id}`;
			eventBus.emit({
				type: "session_ended",
				streamId: sessionId,
				sessionId,
				agentId,
				taskId: null,
				requestId: id,
				sourceKind: "subscription",
				sourceId,
				outcome: "crashed",
				errorMessage,
				timestamp: Date.now(),
			});
		}

		await seedRequest(runnerDb, requestId, agentId, new Date().toISOString());
		await recordFailure(requestId);
		const runtime = await startRuntime(runnerDb, eventBus);
		try {
			emitFailure(requestId);

			const retry = await vi.waitFor(async () => {
				expect(permanentlyFailed).toHaveLength(0);
				const [row] = await runnerDb
					.select()
					.from(agentSessionRequests)
					.where(eq(agentSessionRequests.attemptCount, 1));
				if (!row) throw new Error("retry was not queued");
				return row;
			});
			expect(retry).toMatchObject({
				sourceId,
				status: "pending",
				errorMessage: null,
				previousError: errorMessage,
			});

			await recordFailure(retry.id);
			emitFailure(retry.id);
			await vi.waitFor(() => expect(permanentlyFailed).toHaveLength(1));
			expect(permanentlyFailed[0]).toMatchObject({ sourceId, agentId });
			const attempts = await runnerDb
				.select()
				.from(agentSessionRequests)
				.where(eq(agentSessionRequests.sourceId, sourceId));
			expect(attempts).toHaveLength(2);
		} finally {
			await runtime.dispose();
		}
	});
});

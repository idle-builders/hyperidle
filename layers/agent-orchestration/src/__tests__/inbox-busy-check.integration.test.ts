/**
 * The inbox busy check respects `maxConcurrentSessions` from the agent's run config.
 * Default is 1 (hold back once one session is active); a higher limit allows that many
 * to run side by side before the row is held back. Applies to task_run, subscription,
 * and the new-turn path of review_answered rows.
 */

import type { InboxRowView, UserView } from "@hyperidle/domain-model";
import type { HarnessAdapter } from "@hyperidle/harness-protocol";
import {
	agentRunConfig,
	agentSessionRequests,
	type RunnerDb,
	sessions,
} from "@hyperidle/runner-db";
import { sessionRunRegistry } from "@hyperidle/session-requests";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { CoreDoor, DoorResult } from "../runner/core-door.js";
import { actOnInboxRow, type HeldAgent, type InboxWorkDeps, NotYet } from "../runner/inbox-work.js";

const TEAM_ID = "team-busycheck";
const AGENT_ID = "agent-busycheck";
const TASK_ID = "task-busycheck";
const THREAD_ID = "thread-busycheck";
const SUB_ID = "sub-busycheck";
const NOW = "2026-10-01T00:00:00.000Z";

function makeDoor(): CoreDoor {
	return {
		call<O>(_key: string, action: string, _input: unknown): Promise<DoorResult<O>> {
			if (action === "open_task") {
				return Promise.resolve({
					ok: true,
					data: {
						task: {
							id: TASK_ID,
							parentTaskId: null,
							teamId: TEAM_ID,
							ownerAgentId: null,
							title: "Busy check task",
							description: null,
							descriptionFormat: "plain",
							doneWhen: [],
							state: "ready",
							dependencies: null,
							threadId: THREAD_ID,
							notes: null,
							createdAt: NOW,
							updatedAt: NOW,
							outcomeVerdict: null,
							outcomeSummary: null,
							outcomeRecordedAt: null,
							outcomeRecordedBy: null,
							tokensActualJson: null,
							sourceDocumentId: null,
							completedAt: null,
							position: 0,
							reasons: [],
							paused: null,
							startedBy: null,
							need: null,
						},
						ancestors: [],
						children: [],
						openBelow: { input: 0, review: 0 },
						tokensActualRollup: null,
						threadId: THREAD_ID,
						attachments: [],
					} as O,
				});
			}
			if (action === "open_thread") {
				return Promise.resolve({
					ok: true,
					data: {
						thread: {
							id: THREAD_ID,
							hostKind: "task",
							hostId: TASK_ID,
							initiatorId: "person-busycheck",
							members: [AGENT_ID, "person-busycheck"],
							title: null,
							computedTitle: "Busy check thread",
							pinned: false,
							resolvedAt: null,
							deletedAt: null,
							lastActiveAt: NOW,
							createdAt: NOW,
						},
						members: [
							{ id: "person-busycheck", name: "Person", avatarUrl: null },
							{ id: AGENT_ID, name: "Builder", avatarUrl: null },
						],
						messages: [
							{
								id: "review-msg-busycheck",
								threadId: THREAD_ID,
								senderId: "person-busycheck",
								type: "verdict",
								payload: { decision: "approve" },
								createdAt: NOW,
								editedAt: null,
								deletedAt: null,
								resolvesMessageId: null,
								parentMessageId: null,
							},
						],
						headMessageId: "review-msg-busycheck",
						hostTitle: null,
					} as O,
				});
			}
			if (action === "search_documents") {
				return Promise.resolve({ ok: true, data: [] as unknown as O });
			}
			return Promise.resolve({
				ok: false,
				problems: [{ code: "not_found", message: "not found" }],
			});
		},
	};
}

function makeAgent(): HeldAgent {
	const userView: UserView = {
		user: {
			id: AGENT_ID,
			kind: "ai",
			name: "Busy Check Agent",
			role: "builder",
			status: "active",
			avatarUrl: null,
			createdAt: NOW,
			agentCategory: "team",
			ownerUserId: null,
			health: null,
			discipline: null,
			what: null,
			hasKey: true,
			teams: [{ id: TEAM_ID, name: "Busy Check Team", isGlobal: false, defaultRunnerId: null }],
			edges: [],
		},
		documentIds: [],
		subscriptions: [
			{
				id: SUB_ID,
				event: "task.changed",
				objectId: null,
				schedule: null,
				paused: false,
				documentId: null,
				nextRunAt: null,
			},
		],
		inbox: null,
	};
	return { key: "test-key", self: userView };
}

async function seedActiveSession(runnerDb: RunnerDb, sessionId: string): Promise<void> {
	await runnerDb.insert(sessions).values({
		id: sessionId,
		agentId: AGENT_ID,
		modelTier: "workhorse",
		startedAt: NOW,
		state: "active",
	});
}

async function countQueuedRequests(runnerDb: RunnerDb): Promise<number> {
	const rows = await runnerDb
		.select({ id: agentSessionRequests.id })
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.agentId, AGENT_ID));
	return rows.length;
}

const taskRunRow: InboxRowView = {
	id: "row-busycheck",
	reason: "task_run",
	change: null,
	subscriptionId: null,
	objectId: TASK_ID,
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

const subscriptionRow: InboxRowView = {
	id: "row-sub-busycheck",
	reason: "subscription",
	change: {
		id: "change-sub-busycheck",
		object: "task",
		objectId: TASK_ID,
		kind: "changed",
		actor: "person-busycheck",
		before: null,
		after: { state: "ready" },
		at: NOW,
	},
	subscriptionId: SUB_ID,
	objectId: null,
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

const reviewAnsweredRow: InboxRowView = {
	id: "row-review-busycheck",
	reason: "review_answered",
	change: {
		id: "change-review-busycheck",
		object: "thread",
		objectId: THREAD_ID,
		kind: "message",
		actor: "person-busycheck",
		before: null,
		after: {
			messageId: "review-msg-busycheck",
			type: "verdict",
			payload: { decision: "approve" },
		},
		at: NOW,
	},
	subscriptionId: null,
	objectId: "review-msg-busycheck",
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

const taskStopRow: InboxRowView = {
	id: "row-stop-busycheck",
	reason: "task_stop",
	change: null,
	subscriptionId: null,
	objectId: TASK_ID,
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

describe("inbox busy check", () => {
	test("holds back a task_run row when the agent has one active session and limit is 1", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedActiveSession(runnerDb, "session-limit1-active");
		// No agentRunConfig row → default maxConcurrentSessions=1

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await expect(actOnInboxRow(deps, makeAgent(), taskRunRow)).rejects.toBeInstanceOf(NotYet);
		expect(await countQueuedRequests(runnerDb)).toBe(0);
	});

	test("admits a task_run row when the agent has one active session and limit is 2", async ({
		runnerDb,
		eventBus,
	}) => {
		await runnerDb.insert(agentRunConfig).values({
			agentUserId: AGENT_ID,
			maxConcurrentSessions: 2,
		});
		await seedActiveSession(runnerDb, "session-limit2-active");

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), taskRunRow);
		expect(await countQueuedRequests(runnerDb)).toBe(1);
	});

	test("holds back a task_run row when active + pending equals the limit", async ({
		runnerDb,
		eventBus,
	}) => {
		await runnerDb.insert(agentRunConfig).values({
			agentUserId: AGENT_ID,
			maxConcurrentSessions: 2,
		});
		await seedActiveSession(runnerDb, "session-limit2-active2");
		// Seed a pending request so active(1) + pending(1) == 2 == limit
		await runnerDb.insert(agentSessionRequests).values({
			id: "pending-busycheck",
			sourceKind: "subscription",
			sourceId: "fire-pending",
			streamId: "subscription:fire-pending",
			agentId: AGENT_ID,
			teamId: TEAM_ID,
			promptMode: "subscription",
			idempotencyKey: "pending-busycheck",
			sourceCorrelationJson: JSON.stringify({ subscriptionId: "sub-pending", teamId: TEAM_ID }),
			payloadJson: JSON.stringify({}),
			status: "pending",
			createdAt: NOW,
			updatedAt: NOW,
		});

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await expect(actOnInboxRow(deps, makeAgent(), taskRunRow)).rejects.toBeInstanceOf(NotYet);
		// Only the seeded pending row — no new one was added
		expect(await countQueuedRequests(runnerDb)).toBe(1);
	});

	test("holds back a subscription row when the agent is at its session limit", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedActiveSession(runnerDb, "session-sub-active");
		// Default limit 1 → 1 active session → hold back

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await expect(actOnInboxRow(deps, makeAgent(), subscriptionRow)).rejects.toBeInstanceOf(NotYet);
		expect(await countQueuedRequests(runnerDb)).toBe(0);
	});

	test("admits a subscription row when the agent has a slot free (limit 2, 1 active)", async ({
		runnerDb,
		eventBus,
	}) => {
		await runnerDb.insert(agentRunConfig).values({
			agentUserId: AGENT_ID,
			maxConcurrentSessions: 2,
		});
		await seedActiveSession(runnerDb, "session-sub-active2");

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), subscriptionRow);
		expect(await countQueuedRequests(runnerDb)).toBe(1);
	});

	test("holds back a review_answered new-turn row when the agent is at its session limit", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedActiveSession(runnerDb, "session-review-active");
		// Default limit 1 → hold back; no review session in DB → falls through to new-turn path

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await expect(actOnInboxRow(deps, makeAgent(), reviewAnsweredRow)).rejects.toBeInstanceOf(
			NotYet,
		);
		expect(await countQueuedRequests(runnerDb)).toBe(0);
	});

	test("task_stop row is never held back even when the agent is at its session limit", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedActiveSession(runnerDb, "session-stop-active");
		// Default limit 1 → at limit for task_run/subscription, but task_stop bypasses it.

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		// Must not throw NotYet.
		await expect(actOnInboxRow(deps, makeAgent(), taskStopRow)).resolves.toBeUndefined();
	});

	test("pending row in backoff (retryAfter in future) does not hold a session slot", async ({
		runnerDb,
		eventBus,
	}) => {
		// Simulates the state after an agent-kind failure requeued a request with 1-hour backoff.
		// No active sessions, but one pending retry row whose retryAfter has not elapsed.
		const retryAfter = new Date(Date.now() + 60 * 60 * 1000).toISOString();
		await runnerDb.insert(agentSessionRequests).values({
			id: "pending-backoff",
			sourceKind: "subscription",
			sourceId: "fire-backoff",
			streamId: "subscription:fire-backoff",
			agentId: AGENT_ID,
			teamId: TEAM_ID,
			promptMode: "subscription",
			idempotencyKey: "pending-backoff",
			sourceCorrelationJson: JSON.stringify({ subscriptionId: "sub-backoff", teamId: TEAM_ID }),
			payloadJson: JSON.stringify({}),
			status: "pending",
			retryAfter,
			attemptCount: 1,
			createdAt: NOW,
			updatedAt: NOW,
		});

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		// Must NOT throw NotYet — a row stuck in backoff is not "work in progress"
		// and must not occupy a concurrency slot.
		await actOnInboxRow(deps, makeAgent(), taskRunRow);
		// The backoff row + 1 new request queued by the inbox row.
		expect(await countQueuedRequests(runnerDb)).toBe(2);
	});
});

test("stops the shared server session when only a pending retry remains", async ({
	runnerDb,
	eventBus,
}) => {
	const sessionId = "shared-session";
	await runnerDb.insert(agentSessionRequests).values({
		id: "pending-retry",
		agentId: AGENT_ID,
		sourceKind: "task",
		sourceId: TASK_ID,
		taskId: TASK_ID,
		streamId: `task:${TASK_ID}`,
		idempotencyKey: "pending-retry",
		sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: TEAM_ID }),
		payloadJson: JSON.stringify({ callingThreadId: THREAD_ID }),
		promptMode: "task",
		status: "pending",
		attemptCount: 1,
		serverSessionId: sessionId,
		createdAt: NOW,
		updatedAt: NOW,
	});
	const reports: unknown[] = [];
	const giveUpNotes: unknown[] = [];
	eventBus.on("run_failed_permanently", (event) => giveUpNotes.push(event));
	const deps = {
		db: runnerDb,
		eventBus,
		door: makeDoor(),
		sessionReporter: {
			async report(input: unknown) {
				reports.push(input);
			},
		},
	};
	const row: InboxRowView = { ...taskRunRow, reason: "stop", objectId: sessionId };

	await actOnInboxRow(deps, makeAgent(), row);
	await actOnInboxRow(deps, makeAgent(), row);

	expect(await runnerDb.select().from(agentSessionRequests)).toEqual([
		expect.objectContaining({ id: "pending-retry", status: "cancelled", sessionId: null }),
	]);
	expect(reports).toEqual([
		{
			agentId: AGENT_ID,
			sessionId,
			taskId: TASK_ID,
			threadId: THREAD_ID,
			state: "ended",
			outcome: "stopped",
		},
	]);
	expect(giveUpNotes).toEqual([]);
});

test("a task handed away stops its run's held process", async ({ runnerDb, eventBus }) => {
	await runnerDb.insert(sessions).values({
		id: "session-held",
		agentId: AGENT_ID,
		taskId: TASK_ID,
		modelTier: "workhorse",
		startedAt: NOW,
		state: "active",
	});
	const stopSession = vi.fn(async () => ({
		outcome: "stopped" as const,
		tokenUsage: { byTier: {} },
	}));
	const aborts: string[] = [];
	sessionRunRegistry.register("session-held", {
		signalAbort: (reason) => aborts.push(reason),
		handle: { sessionId: "session-held" },
		adapter: { stopSession } as unknown as HarnessAdapter,
	});

	try {
		await actOnInboxRow({ db: runnerDb, eventBus, door: makeDoor() }, makeAgent(), taskStopRow);
	} finally {
		sessionRunRegistry.deregister("session-held");
	}

	expect(stopSession).toHaveBeenCalledOnce();
	expect(aborts).toEqual(["return"]);
	const [row] = await runnerDb.select().from(sessions).where(eq(sessions.id, "session-held"));
	expect(row?.state).toBe("done");
});

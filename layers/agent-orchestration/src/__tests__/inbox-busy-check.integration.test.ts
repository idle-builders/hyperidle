/**
 * The inbox holds a new run back only while the agent's last run in the same place (task
 * or thread) is live; runs elsewhere go ahead side by side. Applies to task_run, knowledge,
 * and the new-turn path of review_answered rows.
 */

import type { InboxRowView, UserView } from "@hyperidle/domain-model";
import type { HarnessAdapter } from "@hyperidle/harness-protocol";
import { recordReviewSession } from "@hyperidle/run-orchestration";
import { agentSessionRequests, type RunnerDb, sessions } from "@hyperidle/runner-db";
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
const NOW = "2026-10-01T00:00:00.000Z";

function makeDoor(approvedTask?: { workflowId: string | null; close: () => void }): CoreDoor {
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
							state: approvedTask ? "in_progress" : "ready",
							workflowId: approvedTask?.workflowId ?? null,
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
								type: approvedTask ? "review" : "verdict",
								payload: approvedTask
									? { taskId: TASK_ID, title: "Ready", reasoning: ["Built it"] }
									: { decision: "approve" },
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
			if (action === "search_documents" || action === "search_sessions") {
				return Promise.resolve({ ok: true, data: [] as unknown as O });
			}
			if (action === "edit_task" && approvedTask) {
				approvedTask.close();
				return Promise.resolve({ ok: true, data: {} as O });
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
		follows: [],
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

/** A run of the agent's that is live on `streamId`. */
async function seedLiveRun(
	runnerDb: RunnerDb,
	id: string,
	streamId: string,
	agentId = AGENT_ID,
): Promise<void> {
	await seedActiveSession(runnerDb, `session-${id}`);
	await runnerDb.insert(agentSessionRequests).values({
		id,
		sourceKind: "task",
		sourceId: `fire-${id}`,
		streamId,
		agentId,
		teamId: TEAM_ID,
		promptMode: "task",
		idempotencyKey: id,
		sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: TEAM_ID }),
		payloadJson: JSON.stringify({}),
		status: "running",
		sessionId: `session-${id}`,
		createdAt: NOW,
		updatedAt: NOW,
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
	followId: null,
	objectId: TASK_ID,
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
	followId: null,
	objectId: "review-msg-busycheck",
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

const taskStopRow: InboxRowView = {
	id: "row-stop-busycheck",
	reason: "task_stop",
	change: null,
	followId: null,
	objectId: TASK_ID,
	createdAt: NOW,
	seenAt: null,
	readAt: null,
};

describe("inbox busy check", () => {
	test.for([
		["ordinary", null, 1],
		["workflow", "ship", 0],
	] as const)(
		"leaves workflow progression to core and still closes ordinary tasks after approval (%s)",
		async ([, workflowId, closes], { runnerDb, eventBus }) => {
			const close = vi.fn();
			const door = makeDoor({ workflowId, close });
			await actOnInboxRow({ db: runnerDb, eventBus, door }, makeAgent(), reviewAnsweredRow);
			expect(close).toHaveBeenCalledTimes(closes);
		},
	);

	test("a new owner waits for the old owner's local run to finish handing off the task", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedLiveRun(runnerDb, "handoff", `task:${TASK_ID}`, "prior-owner");
		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await expect(actOnInboxRow(deps, makeAgent(), taskRunRow)).rejects.toBeInstanceOf(NotYet);

		await runnerDb
			.update(agentSessionRequests)
			.set({ status: "completed" })
			.where(eq(agentSessionRequests.id, "handoff"));
		await actOnInboxRow(deps, makeAgent(), taskRunRow);
		expect(await countQueuedRequests(runnerDb)).toBe(1);
	});

	test.for([
		["task_run", taskRunRow, `task:${TASK_ID}`],
		["review_answered new turn", reviewAnsweredRow, `thread:${THREAD_ID}`],
	] as const)(
		"holds back a %s row while the agent's last run there is live",
		async ([, row, streamId], { runnerDb, eventBus }) => {
			await seedLiveRun(runnerDb, "live-there", streamId);

			const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
			await expect(actOnInboxRow(deps, makeAgent(), row)).rejects.toBeInstanceOf(NotYet);
			expect(await countQueuedRequests(runnerDb)).toBe(1);
		},
	);

	test.for([["task_run", taskRunRow]] as const)(
		"admits a %s row while the agent is live somewhere else",
		async ([, row], { runnerDb, eventBus }) => {
			await seedLiveRun(runnerDb, "live-elsewhere", "thread:some-other-thread");

			const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
			await actOnInboxRow(deps, makeAgent(), row);
			expect(await countQueuedRequests(runnerDb)).toBe(2);
		},
	);

	test("task_stop row is never held back while the agent's run on the task is live", async ({
		runnerDb,
		eventBus,
	}) => {
		await seedLiveRun(runnerDb, "live-on-task", `task:${TASK_ID}`);

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		// Must not throw NotYet.
		await expect(actOnInboxRow(deps, makeAgent(), taskStopRow)).resolves.toBeUndefined();
	});

	test("pending row in backoff (retryAfter in future) does not hold its slot", async ({
		runnerDb,
		eventBus,
	}) => {
		// Simulates the state after an agent-kind failure requeued a request with 1-hour backoff.
		// No active sessions, but one pending retry row whose retryAfter has not elapsed.
		const retryAfter = new Date(Date.now() + 60 * 60 * 1000).toISOString();
		await runnerDb.insert(agentSessionRequests).values({
			id: "pending-backoff",
			sourceKind: "task",
			sourceId: "fire-backoff",
			streamId: `task:${TASK_ID}`,
			agentId: AGENT_ID,
			teamId: TEAM_ID,
			promptMode: "task",
			idempotencyKey: "pending-backoff",
			sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: TEAM_ID }),
			payloadJson: JSON.stringify({}),
			status: "pending",
			retryAfter,
			attemptCount: 1,
			createdAt: NOW,
			updatedAt: NOW,
		});

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		// Must NOT throw NotYet — a row stuck in backoff is not "work in progress"
		// and must not hold the slot. Use reviewAnsweredRow (queues to thread stream)
		// to avoid the idempotency guard on the pending task stream.
		await actOnInboxRow(deps, makeAgent(), reviewAnsweredRow);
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

test.for([
	["live session", "in_progress", 2],
	["new turn", "in_progress", 2],
	["live session, read before core moves the task", "review", 1],
] as const)(
	"an approval tells its worker the next review (%s)",
	async ([path, state, workflowStep], { runnerDb, eventBus }) => {
		if (path.startsWith("live session")) {
			await seedActiveSession(runnerDb, "session-asked");
			await recordReviewSession(
				runnerDb,
				{ reviewMessageId: "review-msg-busycheck", sessionId: "session-asked" },
				NOW,
			);
		}
		const base = makeDoor({ workflowId: "wf-ship", close: () => undefined });
		const openedTask = vi.fn();
		const door: CoreDoor = {
			async call<O>(key: string, action: string, input: unknown): Promise<DoorResult<O>> {
				if (action === "search_workflows") {
					const steps = [
						{ who: { type: "agent", agentId: AGENT_ID } },
						{ who: { type: "program", program: "codex" }, review: true },
						{ who: { type: "person", userId: "person-busycheck" }, review: true },
					];
					return { ok: true, data: [{ id: "wf-ship", name: "Ship a change", steps }] as O };
				}
				if (action === "search_users") return { ok: true, data: [{ name: "Tess" }] as O };
				const answer = await base.call<O>(key, action, input);
				if (action !== "open_task" || !answer.ok) return answer;
				openedTask();
				const view = answer.data as { task: Record<string, unknown> };
				return {
					ok: true,
					data: {
						...view,
						task: { ...view.task, ownerAgentId: AGENT_ID, state, workflowStep, workflowRound: 0 },
					} as O,
				};
			},
		};
		const delivered: string[] = [];
		const deliver = vi
			.spyOn(sessionRunRegistry, "deliverToSession")
			.mockImplementation(async (_sessionId, text) => {
				delivered.push(text);
				return "delivered";
			});
		try {
			await actOnInboxRow({ db: runnerDb, eventBus, door }, makeAgent(), reviewAnsweredRow);
		} finally {
			deliver.mockRestore();
		}
		const [queued] = await runnerDb.select().from(agentSessionRequests);
		const payload = JSON.parse(queued?.payloadJson ?? "{}") as {
			transcript?: { payload: string }[];
		};
		const verdict = path.startsWith("live session")
			? delivered[0]
			: (JSON.parse(payload.transcript?.at(-1)?.payload ?? "{}") as { text?: string }).text;
		expect(verdict).toContain('Workflow step:** "Ship a change", step 3 of 3.');
		expect(verdict).toContain("send a review with send_message and wait: Tess reviews it next");
		expect(openedTask).toHaveBeenCalledOnce();
	},
);

/**
 * When an agent is messaged in a thread where it already has a finished resumable
 * session, actOnMessage queues a resume run carrying the message text, the prior
 * session's task id and sandbox path.
 * When no resumable session exists, it queues a fresh thread turn instead.
 */

import type { InboxRowView, UserView } from "@hyperidle/domain-model";
import { agentSessionRequests, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { CoreDoor, DoorResult } from "../runner/core-door.js";
import { actOnInboxRow, type HeldAgent, type InboxWorkDeps } from "../runner/inbox-work.js";

const AGENT_ID = "agent-resume-test";
const SENDER_ID = "person-resume-test";
const THREAD_ID = "thread-resume-test";
const TASK_ID = "task-resume-test";
const NOW = "2026-10-01T00:00:00.000Z";
const SANDBOX = "/tmp/test-sandbox-resume";
const HARNESS_SESSION_ID = "native-resume-abc";
const MESSAGE_TEXT = "hello please continue";

function makeDoor(): CoreDoor {
	return {
		call<O>(_key: string, action: string, _input: unknown): Promise<DoorResult<O>> {
			if (action === "open_thread") {
				return Promise.resolve({
					ok: true,
					data: {
						thread: {
							id: THREAD_ID,
							hostKind: "task",
							hostId: TASK_ID,
							initiatorId: SENDER_ID,
							members: [AGENT_ID, SENDER_ID],
							title: null,
							computedTitle: "Resume test thread",
							pinned: false,
							resolvedAt: null,
							deletedAt: null,
							lastActiveAt: NOW,
							createdAt: NOW,
						},
						members: [
							{ id: AGENT_ID, name: "Resume Agent", avatarUrl: null },
							{ id: SENDER_ID, name: "Alice", avatarUrl: null },
						],
						messages: [
							{
								id: "msg-resume-1",
								threadId: THREAD_ID,
								senderId: SENDER_ID,
								type: "plain",
								payload: { text: MESSAGE_TEXT },
								createdAt: NOW,
								editedAt: null,
								deletedAt: null,
								resolvesMessageId: null,
								parentMessageId: null,
							},
						],
						headMessageId: "msg-resume-1",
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
			name: "Resume Test Agent",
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
			teams: [
				{ id: "team-resume-test", name: "Resume Team", isGlobal: false, defaultRunnerId: null },
			],
			edges: [],
		},
		documentIds: [],
		subscriptions: [],
		inbox: null,
	};
	return { key: "test-key", self: userView };
}

function makeMessageRow(overrides: { objectId?: string } = {}): InboxRowView {
	return {
		id: "row-resume-msg",
		reason: "message",
		change: {
			id: "change-resume-msg",
			object: "thread",
			objectId: THREAD_ID,
			kind: "message",
			actor: SENDER_ID,
			before: null,
			after: {
				messageId: "msg-resume-1",
				type: "plain",
				payload: { text: MESSAGE_TEXT },
			},
			at: NOW,
		},
		subscriptionId: null,
		objectId: overrides.objectId ?? THREAD_ID,
		createdAt: NOW,
		seenAt: null,
		readAt: null,
	};
}

describe("agent message resume", () => {
	test("queues a resume run with message text, task id, and sandbox path when a resumable session exists", async ({
		runnerDb,
		eventBus,
	}) => {
		await runnerDb.insert(sessions).values({
			id: "done-session-resume-1",
			agentId: AGENT_ID,
			modelTier: "fast",
			startedAt: new Date(Date.now() - 60_000).toISOString(),
			state: "done",
			taskId: TASK_ID,
			sandboxSnapshot: SANDBOX,
			harnessSessionId: HARNESS_SESSION_ID,
			sourceKind: "assistant",
			sourceId: "msg-prev-resume-1",
			sourceCorrelationJson: JSON.stringify({
				threadId: THREAD_ID,
				messageId: "msg-prev-resume-1",
				userId: SENDER_ID,
				agentId: AGENT_ID,
			}),
		});

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), makeMessageRow());

		const rows = await runnerDb
			.select({
				payloadJson: agentSessionRequests.payloadJson,
				streamId: agentSessionRequests.streamId,
			})
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.agentId, AGENT_ID));

		expect(rows, "one resume request must be queued").toHaveLength(1);
		const row = rows[0];
		const payload = JSON.parse(row?.payloadJson ?? "{}") as Record<string, unknown>;
		const resume = payload.resume as Record<string, unknown> | undefined;

		expect(resume, "queued run must carry resume").toBeDefined();
		expect(resume?.harnessSessionId, "resume must carry the prior harnessSessionId").toBe(
			HARNESS_SESSION_ID,
		);
		expect(resume?.sandboxPath, "resume must carry the prior sandbox path").toBe(SANDBOX);
		expect(resume?.taskId, "resume must carry the prior task id").toBe(TASK_ID);
		expect(resume?.decision, "resume must use message decision for plain thread messages").toBe(
			"message",
		);
		expect(
			(resume?.answer as { text?: string } | undefined)?.text,
			"resume must embed the message text as raw text",
		).toContain(MESSAGE_TEXT);
		expect(row?.streamId, "stream must be scoped to the thread").toBe(`thread:${THREAD_ID}`);
	});

	test("resumes a task-run session when its sourceCorrelation includes a threadId", async ({
		runnerDb,
		eventBus,
	}) => {
		// A task-run session stores sourceKind "task" with {taskId,teamId,threadId} in its correlation.
		await runnerDb.insert(sessions).values({
			id: "done-session-task-run-1",
			agentId: AGENT_ID,
			modelTier: "fast",
			startedAt: new Date(Date.now() - 60_000).toISOString(),
			state: "done",
			taskId: TASK_ID,
			sandboxSnapshot: SANDBOX,
			harnessSessionId: HARNESS_SESSION_ID,
			sourceKind: "task",
			sourceId: TASK_ID,
			sourceCorrelationJson: JSON.stringify({
				taskId: TASK_ID,
				teamId: "team-resume-test",
				threadId: THREAD_ID,
			}),
		});

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), makeMessageRow());

		const rows = await runnerDb
			.select({
				payloadJson: agentSessionRequests.payloadJson,
				streamId: agentSessionRequests.streamId,
			})
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.agentId, AGENT_ID));

		expect(rows, "one resume request must be queued for a task-run session").toHaveLength(1);
		const payload = JSON.parse(rows[0]?.payloadJson ?? "{}") as Record<string, unknown>;
		const resume = payload.resume as Record<string, unknown> | undefined;

		expect(resume, "task-run resume must carry a resume block").toBeDefined();
		expect(resume?.harnessSessionId).toBe(HARNESS_SESSION_ID);
		expect(resume?.taskId, "task id must be carried from the task-run session").toBe(TASK_ID);
		expect(resume?.decision).toBe("message");
	});

	test("queues a fresh thread turn when no resumable session exists", async ({
		runnerDb,
		eventBus,
	}) => {
		// No prior session seeded — `findResumableSessionForThread` returns undefined.
		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), makeMessageRow());

		const rows = await runnerDb
			.select({ payloadJson: agentSessionRequests.payloadJson })
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.agentId, AGENT_ID));

		expect(rows, "one fresh-turn request must be queued").toHaveLength(1);
		const payload = JSON.parse(rows[0]?.payloadJson ?? "{}") as Record<string, unknown>;
		expect(payload.resume, "fresh turn must not carry resume").toBeUndefined();
	});
});

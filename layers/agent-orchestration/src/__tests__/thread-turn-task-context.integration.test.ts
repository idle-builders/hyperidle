/**
 * When a non-owner agent is woken in a task's thread, the queued run carries
 * the full task context bundle and the task id, so its working folder is
 * <space>/tasks/<taskId>/ and its return gate is send_message.
 */

import type { InboxRowView, TaskListItem, TaskView, UserView } from "@hyperidle/domain-model";
import { agentSessionRequests } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import type { CoreDoor, DoorResult } from "../runner/core-door.js";
import { actOnInboxRow, type HeldAgent, type InboxWorkDeps } from "../runner/inbox-work.js";

const AGENT_ID = "agent-collab-test";
const OWNER_ID = "agent-owner-test";
const SENDER_ID = "person-collab-test";
const THREAD_ID = "thread-collab-test";
const TASK_ID = "task-collab-test";
const TEAM_ID = "team-collab-test";
const NOW = "2026-10-01T00:00:00.000Z";
const MESSAGE_TEXT = "can you help with this?";

function makeDoor(): CoreDoor {
	return {
		call<O>(_key: string, action: string, input: unknown): Promise<DoorResult<O>> {
			if (action === "open_thread") {
				return Promise.resolve({
					ok: true,
					data: {
						thread: {
							id: THREAD_ID,
							hostKind: "team",
							hostId: TEAM_ID,
							initiatorId: SENDER_ID,
							members: [AGENT_ID, SENDER_ID, OWNER_ID],
							title: null,
							computedTitle: "Task thread",
							pinned: false,
							resolvedAt: null,
							deletedAt: null,
							lastActiveAt: NOW,
							createdAt: NOW,
						},
						members: [
							{ id: AGENT_ID, name: "Collab Agent", avatarUrl: null },
							{ id: SENDER_ID, name: "Alice", avatarUrl: null },
							{ id: OWNER_ID, name: "Owner Agent", avatarUrl: null },
						],
						messages: [
							{
								id: "msg-collab-1",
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
						headMessageId: "msg-collab-1",
						hostTitle: null,
					} as O,
				});
			}
			if (action === "search_tasks") {
				const typedInput = input as { threadId?: string };
				if (typedInput.threadId === THREAD_ID) {
					const task: TaskListItem = {
						id: TASK_ID,
						parentTaskId: null,
						teamId: TEAM_ID,
						ownerAgentId: OWNER_ID,
						title: "Build a feature",
						description: "Add the new widget",
						descriptionFormat: "markdown",
						doneWhen: [],
						state: "in_progress",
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
					};
					return Promise.resolve({ ok: true, data: [task] as unknown as O });
				}
				return Promise.resolve({ ok: true, data: [] as unknown as O });
			}
			if (action === "open_task") {
				const typedInput = input as { id?: string };
				if (typedInput.id === TASK_ID) {
					const taskView: TaskView = {
						task: {
							id: TASK_ID,
							parentTaskId: null,
							teamId: TEAM_ID,
							ownerAgentId: OWNER_ID,
							title: "Build a feature",
							description: "Add the new widget",
							descriptionFormat: "markdown",
							doneWhen: [],
							state: "in_progress",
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
					};
					return Promise.resolve({ ok: true, data: taskView as unknown as O });
				}
				return Promise.resolve({
					ok: false,
					problems: [{ code: "not_found", message: "task not found" }],
				});
			}
			if (action === "search_documents") {
				return Promise.resolve({ ok: true, data: [] as unknown as O });
			}
			if (action === "search_sessions") {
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
			name: "Collab Agent",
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
			teams: [{ id: TEAM_ID, name: "Alpha Team", isGlobal: false, defaultRunnerId: null }],
			edges: [],
		},
		documentIds: [],
		subscriptions: [],
		inbox: null,
	};
	return { key: "test-key", self: userView };
}

function makeMessageRow(): InboxRowView {
	return {
		id: "row-collab-msg",
		reason: "message",
		change: {
			id: "change-collab-msg",
			object: "thread",
			objectId: THREAD_ID,
			kind: "message",
			actor: SENDER_ID,
			before: null,
			after: {
				messageId: "msg-collab-1",
				type: "plain",
				payload: { text: MESSAGE_TEXT },
			},
			at: NOW,
		},
		subscriptionId: null,
		objectId: THREAD_ID,
		createdAt: NOW,
		seenAt: null,
		readAt: null,
	};
}

describe("thread turn task context — non-owner", () => {
	test("non-owner message in a task thread queues a run with task id and task context bundle", async ({
		runnerDb,
		eventBus,
	}) => {
		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: makeDoor() };
		await actOnInboxRow(deps, makeAgent(), makeMessageRow());

		const rows = await runnerDb
			.select({
				taskId: agentSessionRequests.taskId,
				sourceKind: agentSessionRequests.sourceKind,
				payloadJson: agentSessionRequests.payloadJson,
				sourceCorrelationJson: agentSessionRequests.sourceCorrelationJson,
				streamId: agentSessionRequests.streamId,
			})
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.agentId, AGENT_ID));

		expect(rows, "one run must be queued").toHaveLength(1);
		const row = rows[0];
		expect(row?.taskId, "queued run must carry the task id").toBe(TASK_ID);
		expect(row?.sourceKind, "source kind must stay assistant (not task)").toBe("assistant");
		expect(row?.streamId, "stream must be scoped to the thread").toBe(`thread:${THREAD_ID}`);

		const payload = JSON.parse(row?.payloadJson ?? "{}") as Record<string, unknown>;
		const bundle = payload.contextBundle as Record<string, unknown> | undefined;
		expect(bundle?.kind, "context bundle kind must be task").toBe("task");
		const task = bundle?.task as Record<string, unknown> | undefined;
		expect(task?.id, "bundle must carry the task id").toBe(TASK_ID);
		expect(task?.title, "bundle must carry the task title").toBe("Build a feature");

		const correlation = JSON.parse(row?.sourceCorrelationJson ?? "{}") as Record<string, unknown>;
		expect(correlation.threadId, "source correlation must carry threadId for resume").toBe(
			THREAD_ID,
		);
	});

	test("message in a thread with no associated task queues a plain thread turn", async ({
		runnerDb,
		eventBus,
	}) => {
		// Door returns no tasks for the thread.
		const noTaskDoor: CoreDoor = {
			call<O>(_key: string, action: string, _input: unknown): Promise<DoorResult<O>> {
				if (action === "open_thread") {
					return Promise.resolve({
						ok: true,
						data: {
							thread: {
								id: THREAD_ID,
								hostKind: "team",
								hostId: TEAM_ID,
								initiatorId: SENDER_ID,
								members: [AGENT_ID, SENDER_ID],
								title: null,
								computedTitle: "Plain thread",
								pinned: false,
								resolvedAt: null,
								deletedAt: null,
								lastActiveAt: NOW,
								createdAt: NOW,
							},
							members: [
								{ id: AGENT_ID, name: "Collab Agent", avatarUrl: null },
								{ id: SENDER_ID, name: "Alice", avatarUrl: null },
							],
							messages: [
								{
									id: "msg-collab-1",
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
							headMessageId: "msg-collab-1",
							hostTitle: null,
						} as O,
					});
				}
				if (action === "search_tasks") {
					return Promise.resolve({ ok: true, data: [] as unknown as O });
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

		const deps: InboxWorkDeps = { db: runnerDb, eventBus, door: noTaskDoor };
		await actOnInboxRow(deps, makeAgent(), makeMessageRow());

		const rows = await runnerDb
			.select({
				taskId: agentSessionRequests.taskId,
				payloadJson: agentSessionRequests.payloadJson,
			})
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.agentId, AGENT_ID));

		expect(rows, "one run must be queued").toHaveLength(1);
		const row = rows[0];
		expect(row?.taskId, "plain thread turn must have no task id").toBeNull();
		const payload = JSON.parse(row?.payloadJson ?? "{}") as Record<string, unknown>;
		const bundle = payload.contextBundle as Record<string, unknown> | undefined;
		// hasKey=true but run=undefined, so contextBundle is absent for non-run agents in plain threads
		expect(bundle?.kind, "plain thread must not carry task context").not.toBe("task");
	});
});

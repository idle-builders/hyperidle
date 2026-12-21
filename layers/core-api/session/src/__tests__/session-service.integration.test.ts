/**
 * Session service + actions: DB-level integration.
 *
 * Tests the session-service functions and the edit_session/search_sessions
 * action logic (task-state reactions, dispatch-attempt transitions, auth guard)
 * against a real PGlite instance.
 */

import {
	agentSessions,
	type HyperIdleDb,
	taskDispatchAttempts,
	tasks,
	teams,
	threads,
	users,
} from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { EventBus } from "@hyperidle/event-bus";
import {
	addTaskTokens,
	taskDispatchAttemptStore,
	transitionTaskToInProgress,
} from "@hyperidle/task";
import { eq } from "drizzle-orm";
import { createSessionActions } from "../session-actions.js";
import * as sessionDb from "../session-service.js";

const AGENT_ID = "agent-session-1";
const OTHER_ID = "agent-session-2";
const TEAM_ID = "team-session-1";
const TASK_ID = "task-session-1";
const THREAD_ID = "thr-session-1";
const NOW = "2026-12-04T10:00:00.000Z";

async function seedWorld(db: HyperIdleDb): Promise<void> {
	await db.insert(teams).values({ id: TEAM_ID, name: "Session Test Team", createdAt: NOW });
	await db.insert(users).values([
		{
			id: AGENT_ID,
			kind: "ai",
			name: "Session Agent",
			role: "builder",
			status: "active",
			createdAt: NOW,
		},
		{
			id: OTHER_ID,
			kind: "ai",
			name: "Other Agent",
			role: "builder",
			status: "active",
			createdAt: NOW,
		},
	]);
	await db.insert(threads).values({
		id: THREAD_ID,
		hostKind: "team",
		hostId: TEAM_ID,
		initiatorId: AGENT_ID,
		participants: "[]",
		lastActiveAt: NOW,
		createdAt: NOW,
	});
	await db.insert(tasks).values({
		id: TASK_ID,
		parentTaskId: null,
		teamId: TEAM_ID,
		ownerAgentId: AGENT_ID,
		title: "Session task",
		state: "accepted",
		threadId: THREAD_ID,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

function makeCtx(db: HyperIdleDb, actor: string) {
	return {
		actor,
		db,
		eventBus: { publish: async () => {} } as unknown as EventBus,
		now: NOW,
	};
}

function makeDeps(_db: HyperIdleDb) {
	return {
		visibleThreads: async () => new Set<string>(),
		task: {
			transitionToInProgress: (exec: HyperIdleDb, taskId: string, now: string) =>
				transitionTaskToInProgress(exec, taskId, now),
			mergeTokens: (exec: HyperIdleDb, taskId: string, tokensJson: string, now: string) =>
				addTaskTokens(exec, taskId, tokensJson, now),
		},
		attempt: {
			markRunning: (exec: HyperIdleDb, taskId: string, agentId: string, now: string) =>
				taskDispatchAttemptStore.markRunning(exec, taskId, agentId, now),
			markEnded: (
				exec: HyperIdleDb,
				taskId: string,
				agentId: string,
				status: "completed" | "failed" | "cancelled",
				now: string,
			) => taskDispatchAttemptStore.markEnded(exec, taskId, agentId, status, now),
		},
		agents: {
			findAgent: async (_db2: HyperIdleDb, _id: string) =>
				({ ownerUserId: null, teamIds: [] as readonly string[] }) as const,
			findActorTeamIds: async (_db2: HyperIdleDb, _actorId: string) => [] as readonly string[],
		},
		inbox: {
			insertStopRow: async (_db2: HyperIdleDb, _agentId: string, _sessionId: string) => {
				/* no-op in tests */
			},
		},
	};
}

describe("session-service", () => {
	test("upsertSession creates and returns a session row", async ({ db }) => {
		await seedWorld(db);
		const { session } = await sessionDb.upsertSession(db, {
			id: "sess-1",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "queued",
		});
		expect(session.id).toBe("sess-1");
		expect(session.state).toBe("queued");
		expect(session.agentId).toBe(AGENT_ID);
		expect(session.taskId).toBe(TASK_ID);
	});

	test("upsertSession updates existing row on conflict", async ({ db }) => {
		await seedWorld(db);
		await sessionDb.upsertSession(db, { id: "sess-upd", agentId: AGENT_ID, state: "queued" });
		const { session: updated } = await sessionDb.upsertSession(db, {
			id: "sess-upd",
			agentId: AGENT_ID,
			state: "running",
		});
		expect(updated.state).toBe("running");
	});

	test("searchSessions filters by taskId", async ({ db }) => {
		await seedWorld(db);
		await sessionDb.upsertSession(db, {
			id: "sess-t1",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "queued",
		});
		// Null taskId: not attached to any task, so it won't appear in the TASK_ID filter.
		await sessionDb.upsertSession(db, {
			id: "sess-t2",
			agentId: AGENT_ID,
			taskId: null,
			state: "queued",
		});
		const rows = await sessionDb.searchSessions(db, { taskId: TASK_ID });
		expect(rows.length).toBe(1);
		expect(rows[0]?.id).toBe("sess-t1");
	});
});

describe("edit_session action", () => {
	test("state running transitions task to in_progress and marks attempt running", async ({
		db,
	}) => {
		await seedWorld(db);
		await taskDispatchAttemptStore.insertAttempt(db, {
			taskId: TASK_ID,
			occasion: "accepted",
			agentId: AGENT_ID,
			now: NOW,
		});
		const actions = createSessionActions(makeDeps(db));
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		const result = await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-run",
			taskId: TASK_ID,
			state: "running",
			attempt: 1,
		});
		expect(result.ok).toBe(true);

		const [task] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
		expect(task?.state).toBe("in_progress");

		const [attempt] = await db
			.select()
			.from(taskDispatchAttempts)
			.where(eq(taskDispatchAttempts.taskId, TASK_ID))
			.limit(1);
		expect(attempt?.status).toBe("running");
	});

	test("state ended marks attempt completed", async ({ db }) => {
		await seedWorld(db);
		await taskDispatchAttemptStore.insertAttempt(db, {
			taskId: TASK_ID,
			occasion: "accepted",
			agentId: AGENT_ID,
			now: NOW,
		});
		// First move to running
		await taskDispatchAttemptStore.markRunning(db, TASK_ID, AGENT_ID, NOW);

		const actions = createSessionActions(makeDeps(db));
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		const result = await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-end",
			taskId: TASK_ID,
			state: "ended",
			outcome: "completed",
			attempt: 1,
		});
		expect(result.ok).toBe(true);

		const [attempt] = await db
			.select()
			.from(taskDispatchAttempts)
			.where(eq(taskDispatchAttempts.taskId, TASK_ID))
			.limit(1);
		expect(attempt?.status).toBe("completed");
	});

	test("actor cannot update another agent's session", async ({ db }) => {
		await seedWorld(db);
		const actions = createSessionActions(makeDeps(db));
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		// First create a session owned by AGENT_ID
		await editFn!.run(makeCtx(db, AGENT_ID), { id: "sess-auth", state: "queued" });

		// OTHER_ID tries to update it
		const result = await editFn!.run(makeCtx(db, OTHER_ID), {
			id: "sess-auth",
			state: "running",
		});
		expect(result.ok).toBe(false);
		if (!result.ok) {
			expect(result.problems[0]?.code).toBe("forbidden");
		}
	});
});

describe("edit_session token accumulation", () => {
	test("queued report with tokensJson adds to task; ended report adds again", async ({ db }) => {
		await seedWorld(db);
		await taskDispatchAttemptStore.insertAttempt(db, {
			taskId: TASK_ID,
			occasion: "accepted",
			agentId: AGENT_ID,
			now: NOW,
		});
		await taskDispatchAttemptStore.markRunning(db, TASK_ID, AGENT_ID, NOW);
		const actions = createSessionActions(makeDeps(db));
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		// Failed attempt: reports queued with tokens
		await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-tok-accum",
			taskId: TASK_ID,
			state: "queued",
			attempt: 1,
			tokensJson: JSON.stringify({ input: 100, output: 50 }),
		});
		const [afterQueued] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
		expect(JSON.parse(afterQueued?.tokensActualJson ?? "null")).toEqual({ input: 100, output: 50 });

		// Successful final attempt: reports ended with its own tokens
		await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-tok-accum",
			taskId: TASK_ID,
			state: "ended",
			outcome: "completed",
			attempt: 2,
			tokensJson: JSON.stringify({ input: 200, output: 80 }),
		});
		const [afterEnded] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
		expect(JSON.parse(afterEnded?.tokensActualJson ?? "null")).toEqual({ input: 300, output: 130 });
	});
});

describe("edit_session wsPush", () => {
	test("pushes sessions:running, task:<id>, thread:<id>; never user:<agentId>", async ({ db }) => {
		await seedWorld(db);
		await taskDispatchAttemptStore.insertAttempt(db, {
			taskId: TASK_ID,
			occasion: "accepted",
			agentId: AGENT_ID,
			now: NOW,
		});
		const pushed: { topic: string; envelope: unknown }[] = [];
		const deps = {
			...makeDeps(db),
			notify: {
				push: (topic: string, envelope: unknown) => {
					pushed.push({ topic, envelope });
				},
			},
		};
		const actions = createSessionActions(deps);
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-push",
			taskId: TASK_ID,
			threadId: THREAD_ID,
			state: "running",
			attempt: 1,
		});

		const topics = pushed.map((p) => p.topic);
		expect(topics).toContain("sessions:running");
		expect(topics).toContain(`task:${TASK_ID}`);
		expect(topics).toContain(`thread:${THREAD_ID}`);
		expect(topics).not.toContain(`user:${AGENT_ID}`);
	});
});

describe("upsertSession ended-state guard", () => {
	test("queued upsert after ended does not reopen session", async ({ db }) => {
		await seedWorld(db);
		await sessionDb.upsertSession(db, {
			id: "sess-guard",
			agentId: AGENT_ID,
			state: "ended",
			outcome: "failed",
			failureReason: "crash",
		});

		// Late queued report (simulates runner's detached .then racing with retry's give-up)
		await sessionDb.upsertSession(db, {
			id: "sess-guard",
			agentId: AGENT_ID,
			state: "queued",
		});

		const session = await sessionDb.getSession(db, "sess-guard");
		expect(session?.state).toBe("ended");
		expect(session?.outcome).toBe("failed");
		expect(session?.failureReason).toBe("crash");
	});

	test("ended session tokens still accumulate when late queued report arrives", async ({ db }) => {
		await seedWorld(db);
		await taskDispatchAttemptStore.insertAttempt(db, {
			taskId: TASK_ID,
			occasion: "accepted",
			agentId: AGENT_ID,
			now: NOW,
		});
		await taskDispatchAttemptStore.markRunning(db, TASK_ID, AGENT_ID, NOW);
		const actions = createSessionActions(makeDeps(db));
		const editFn = actions.find((a) => a.declaration.name === "edit_session");
		expect(editFn).toBeDefined();

		// First: ended/failed report with tokens
		await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-guard-tok",
			taskId: TASK_ID,
			state: "ended",
			outcome: "failed",
			failureReason: "crash",
			tokensJson: JSON.stringify({ input: 100 }),
		});

		// Late arriving queued report with its own tokens (should not reopen session)
		await editFn!.run(makeCtx(db, AGENT_ID), {
			id: "sess-guard-tok",
			taskId: TASK_ID,
			state: "queued",
			tokensJson: JSON.stringify({ input: 50 }),
		});

		const session = await sessionDb.getSession(db, "sess-guard-tok");
		expect(session?.state).toBe("ended");
		expect(session?.outcome).toBe("failed");
		expect(session?.failureReason).toBe("crash");

		const [task] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
		expect(JSON.parse(task?.tokensActualJson ?? "null")).toEqual({ input: 150 });
	});
});

describe("edit_session idempotency", () => {
	for (const state of ["ended", "queued"] as const) {
		test(`concurrent ${state} report deliveries count tokens once`, async ({ db }) => {
			await seedWorld(db);
			await taskDispatchAttemptStore.insertAttempt(db, {
				taskId: TASK_ID,
				occasion: "accepted",
				agentId: AGENT_ID,
				now: NOW,
			});
			await taskDispatchAttemptStore.markRunning(db, TASK_ID, AGENT_ID, NOW);
			const actions = createSessionActions(makeDeps(db));
			const editFn = actions.find((a) => a.declaration.name === "edit_session");
			expect(editFn).toBeDefined();

			const report = {
				id: "sess-idempotent",
				reportId: "90fa4515-dbe7-48af-a345-51ea06a15175",
				taskId: TASK_ID,
				state,
				tokensJson: JSON.stringify({ input: 100, output: 50 }),
			};

			const results = await Promise.all([
				editFn!.run(makeCtx(db, AGENT_ID), report),
				editFn!.run(makeCtx(db, AGENT_ID), report),
			]);
			expect(results).toMatchObject([{ ok: true }, { ok: true }]);

			const [task] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
			expect(JSON.parse(task?.tokensActualJson ?? "null")).toEqual({ input: 100, output: 50 });
		});
	}
});

describe("addTaskTokens concurrent accumulation", () => {
	test("two concurrent token reports both accumulate on the task", async ({ db }) => {
		await seedWorld(db);

		// Two concurrent calls; both must land — neither may overwrite the other.
		await Promise.all([
			db.transaction(async (tx) => {
				await addTaskTokens(tx, TASK_ID, JSON.stringify({ input: 100 }), NOW);
			}),
			db.transaction(async (tx) => {
				await addTaskTokens(tx, TASK_ID, JSON.stringify({ input: 200 }), NOW);
			}),
		]);

		const [task] = await db.select().from(tasks).where(eq(tasks.id, TASK_ID)).limit(1);
		expect(JSON.parse(task?.tokensActualJson ?? "null")).toEqual({ input: 300 });
	});
});

describe("search_sessions action", () => {
	test.for([{ threadId: "" }, { agentId: "" }, { taskId: "" }])(
		"does not widen an explicit empty filter %j",
		async (filter, { db }) => {
			await seedWorld(db);
			await db.insert(agentSessions).values({ id: "one", agentId: AGENT_ID, state: "running" });
			const search = createSessionActions(makeDeps(db)).find(
				(action) => action.declaration.name === "search_sessions",
			)!;
			expect(await search.run(makeCtx(db, AGENT_ID), filter)).toEqual({ ok: true, data: [] });
		},
	);

	test.for([{ withHandoverNotes: false }, { withHandoverNotes: true }])(
		"fills readable session limits with notes mode $withHandoverNotes",
		async ({ withHandoverNotes }, { db }) => {
			await seedWorld(db);
			const readableThreadId = "readable-thread";
			await db.insert(threads).values({
				id: readableThreadId,
				hostKind: "team",
				hostId: TEAM_ID,
				initiatorId: AGENT_ID,
				participants: "[]",
				lastActiveAt: NOW,
				createdAt: NOW,
			});
			const common = { taskId: TASK_ID, agentId: AGENT_ID, state: "ended", handoverNotes: "Notes" };
			const readableIds = Array.from(
				{ length: 52 },
				(_, index) => `visible-${String(51 - index).padStart(2, "0")}`,
			);
			await db.insert(agentSessions).values([
				...Array.from({ length: 120 }, (_, index) => ({
					...common,
					id: `hidden-${index}`,
					threadId: THREAD_ID,
					queuedAt: "2026-12-04T10:40:00.000Z",
					endedAt: "2026-12-04T10:50:00.000Z",
				})),
				...readableIds.map((id, index) => ({
					...common,
					id,
					threadId: index === 0 ? readableThreadId : null,
					queuedAt: index < 2 ? NOW : null,
					endedAt: NOW,
				})),
				{ ...common, id: "other-agent", agentId: OTHER_ID, queuedAt: NOW, endedAt: NOW },
				{ ...common, id: "other-task", taskId: null, queuedAt: NOW, endedAt: NOW },
				{ ...common, id: "other-state", state: "running", queuedAt: NOW, endedAt: NOW },
			]);
			const searchedThreads: string[][] = [];
			const search = createSessionActions({
				...makeDeps(db),
				visibleThreads: async (_db, _actor, ids) => {
					searchedThreads.push(ids);
					return new Set(ids.filter((id) => id === readableThreadId));
				},
			}).find((action) => action.declaration.name === "search_sessions")!;
			const ctx = makeCtx(db, AGENT_ID);
			const filters = { taskId: TASK_ID, agentId: AGENT_ID, state: "ended", withHandoverNotes };
			expect(await search.run(ctx, { ...filters, limit: 1 })).toMatchObject({
				ok: true,
				data: [{ id: readableIds[0] }],
			});
			expect(await search.run(ctx, filters)).toMatchObject({
				ok: true,
				data: readableIds.slice(0, 50).map((id) => ({ id })),
			});
			expect(await search.run(ctx, { ...filters, limit: 100 })).toMatchObject({
				ok: true,
				data: readableIds.map((id) => ({ id })),
			});
			expect(searchedThreads).not.toContainEqual([]);
			searchedThreads.length = 0;
			expect(await search.run(ctx, { ...filters, threadId: "forbidden-without-sessions" })).toEqual(
				{
					ok: true,
					data: [],
				},
			);
			expect(searchedThreads).toEqual([["forbidden-without-sessions"]]);
		},
	);

	test("finds the latest handover by end time before applying the limit", async ({ db }) => {
		await seedWorld(db);
		await db.insert(agentSessions).values(
			[
				{
					id: "later-start",
					queuedAt: "2026-12-04T10:20:00Z",
					endedAt: "2026-12-04T10:30:00Z",
					handoverNotes: "Older",
				},
				{
					id: "later-end",
					queuedAt: "2026-12-04T10:10:00Z",
					endedAt: "2026-12-04T10:40:00Z",
					handoverNotes: "",
				},
				{
					id: "no-notes",
					queuedAt: "2026-12-04T10:30:00Z",
					endedAt: "2026-12-04T10:50:00Z",
					handoverNotes: null,
				},
			].map((row) => ({ ...row, agentId: AGENT_ID, taskId: TASK_ID, state: "ended" })),
		);
		const search = createSessionActions(makeDeps(db)).find(
			(a) => a.declaration.name === "search_sessions",
		);
		const result = await search?.run(makeCtx(db, AGENT_ID), {
			taskId: TASK_ID,
			state: "ended",
			withHandoverNotes: true,
			limit: 1,
		});
		expect(result).toMatchObject({ ok: true, data: [{ id: "later-end", handoverNotes: "" }] });
	});

	test("returns sessions filtered by state", async ({ db }) => {
		await seedWorld(db);
		await sessionDb.upsertSession(db, {
			id: "s-q",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "queued",
		});
		await sessionDb.upsertSession(db, {
			id: "s-r",
			threadId: THREAD_ID,
			handoverNotes: "Private",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "running",
		});

		const actions = createSessionActions(makeDeps(db));
		const searchFn = actions.find((a) => a.declaration.name === "search_sessions");
		const hidden = await searchFn!.run(makeCtx(db, OTHER_ID), { threadId: THREAD_ID });
		expect(hidden).toMatchObject({ ok: true, data: [] });

		const result = await searchFn!.run(makeCtx(db, AGENT_ID), { taskId: TASK_ID, state: "queued" });
		expect(result.ok).toBe(true);
		if (result.ok) {
			const data = result.data as { id: string }[];
			expect(data.length).toBe(1);
			expect(data[0]?.id).toBe("s-q");
		}
	});
});

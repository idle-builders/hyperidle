import {
	type HyperIdleDb,
	inbox,
	taskDispatchAttempts,
	tasks,
	teams,
	threads,
	users,
	userTeams,
} from "@hyperidle/db";
import { and, eq, sql } from "drizzle-orm";
import type { Hono } from "hono";
import { describe, expect } from "vitest";
import { test } from "../__testing__/test-fixtures.js";
import { buildCoreActions } from "../actions/compose.js";
import { withInboxFault } from "./inbox-fault.js";

const NOW = new Date().toISOString();

function authHeaders(): Record<string, string> {
	return { "X-API-Key": "test-key-run-owner", "Content-Type": "application/json" };
}

async function editTaskRequest(
	app: Hono,
	body: Record<string, unknown>,
): Promise<{ readonly status: number; readonly json: unknown }> {
	const res = await app.request("/api/actions/edit_task", {
		method: "POST",
		headers: authHeaders(),
		body: JSON.stringify(body),
	});
	return { status: res.status, json: await res.json() };
}

async function seedWorld(
	db: HyperIdleDb,
	teamId: string,
	asPerson: (id: string) => Promise<void>,
): Promise<void> {
	await db.insert(teams).values({ id: teamId, name: `Team ${teamId}`, createdAt: NOW });
	await db
		.insert(users)
		.values([
			{
				id: "u-founder-run",
				kind: "human",
				name: "Anna Founder",
				role: "founder",
				status: "active",
				createdAt: NOW,
			},
			{
				id: "system:propagation",
				name: "Propagation System",
				role: "system",
				status: "active",
				createdAt: NOW,
			},
		])
		.onConflictDoNothing();
	await db.insert(userTeams).values({ userId: "u-founder-run", teamId }).onConflictDoNothing();
	await asPerson("u-founder-run");
}

describe("edit_task{startRun:true} — run row creation and task ownership", () => {
	test("creates a run user (kind=ai, run=true) and assigns it as owner", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "run-owner-create";
		await seedWorld(db, teamId, asPerson);

		const res = await editTaskRequest(app, {
			teamId,
			title: "Run-owned task",
			startRun: true,
			state: "accepted",
		});
		expect(res.status).toBe(200);
		const task = (res.json as { data: { task: { id: string; ownerAgentId: string | null } } }).data
			.task;
		expect(task.ownerAgentId).toBeTruthy();

		const [runUser] = await db.select().from(users).where(eq(users.id, task.ownerAgentId!));
		expect(runUser).toMatchObject({
			kind: "ai",
			run: true,
			name: "Claude for Anna",
			ownerUserId: "u-founder-run",
		});

		// The run user must be in the team
		const membership = await db
			.select()
			.from(userTeams)
			.where(and(eq(userTeams.userId, task.ownerAgentId!), eq(userTeams.teamId, teamId)));
		expect(membership).toHaveLength(1);

		// An inbox task_run row must be addressed to the run user
		const inboxRows = await db
			.select()
			.from(inbox)
			.where(and(eq(inbox.userId, task.ownerAgentId!), eq(inbox.reason, "task_run")));
		expect(inboxRows).toHaveLength(1);
		expect(inboxRows[0]!.objectId).toBe(task.id);
	});

	for (const [name, input, code] of [
		["invalid title", { title: " " }, "title_required"],
		["missing thread", { title: "Run-owned task", threadId: "missing" }, "not_found"],
	] as const) {
		test(`a refused start leaves no run behind (${name})`, async ({ db, app, asPerson }) => {
			const teamId = "run-owner-refused";
			await seedWorld(db, teamId, asPerson);

			const result = await editTaskRequest(app, { teamId, startRun: true, ...input });

			expect(result.json).toMatchObject({ problems: [expect.objectContaining({ code })] });
			expect(await db.select().from(users).where(eq(users.run, true))).toEqual([]);
		});
	}

	test("hands a named agent's task and its private thread to a run", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "run-owner-handoff";
		await seedWorld(db, teamId, asPerson);
		const threadId = "run-owner-private-thread";
		await db.insert(users).values({
			id: "named-agent",
			kind: "ai",
			name: "Writer",
			role: "agent",
			status: "active",
			createdAt: NOW,
		});
		await db.insert(threads).values({
			id: threadId,
			hostKind: "user",
			hostId: "u-founder-run",
			initiatorId: "u-founder-run",
			participants: JSON.stringify(["u-founder-run", "named-agent"]),
			createdAt: NOW,
			lastActiveAt: NOW,
		});
		const created = await editTaskRequest(app, {
			teamId,
			threadId,
			title: "Task to hand over",
			state: "accepted",
			ownerAgentId: "named-agent",
		});
		expect(created.status).toBe(200);
		const { id } = (created.json as { data: { task: { id: string } } }).data.task;
		const handedOff = await editTaskRequest(app, { id, startRun: true });
		expect(handedOff.status).toBe(200);
		const { ownerAgentId } = (handedOff.json as { data: { task: { ownerAgentId: string } } }).data
			.task;
		const [thread] = await db.select().from(threads).where(eq(threads.id, threadId));
		expect(JSON.parse(thread!.participants)).toEqual([
			"u-founder-run",
			"named-agent",
			ownerAgentId,
		]);
		const wakes = await db
			.select()
			.from(inbox)
			.where(and(eq(inbox.objectId, id), eq(inbox.reason, "task_run")));
		expect(new Set(wakes.map((row) => row.userId))).toEqual(new Set(["named-agent", ownerAgentId]));
		const [namedAgent] = await db.select().from(users).where(eq(users.id, "named-agent"));
		expect(namedAgent?.status).toBe("active");
	});

	test("startRun on a task a live run owns is refused; a retired run can be replaced", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "run-owner-twice";
		await seedWorld(db, teamId, asPerson);
		const created = await editTaskRequest(app, {
			teamId,
			title: "Run once",
			startRun: true,
			state: "accepted",
		});
		expect(created.status).toBe(200);
		const { id, ownerAgentId: firstRun } = (
			created.json as { data: { task: { id: string; ownerAgentId: string } } }
		).data.task;

		const again = await editTaskRequest(app, { id, startRun: true });
		expect(again.status).toBe(422);
		expect(again.json).toMatchObject({
			problems: [expect.objectContaining({ code: "run_already_owns" })],
		});
		expect(await db.select().from(users).where(eq(users.run, true))).toHaveLength(1);

		await db.update(users).set({ status: "retired" }).where(eq(users.id, firstRun));
		const replaced = await editTaskRequest(app, { id, startRun: true });
		expect(replaced.status).toBe(200);
		const { ownerAgentId } = (replaced.json as { data: { task: { ownerAgentId: string } } }).data
			.task;
		expect(ownerAgentId).not.toBe(firstRun);
	});

	test("concurrent starts create one run, one thread member and one wake", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "run-owner-concurrent";
		await seedWorld(db, teamId, asPerson);
		const created = await editTaskRequest(app, { teamId, title: "Run once", state: "accepted" });
		expect(created.status).toBe(200);
		const { id, threadId } = (created.json as { data: { task: { id: string; threadId: string } } })
			.data.task;

		const results = await Promise.all([
			editTaskRequest(app, { id, startRun: true }),
			editTaskRequest(app, { id, startRun: true }),
		]);
		expect(results.map(({ status }) => status).sort()).toEqual([200, 422]);
		expect(results.find(({ status }) => status === 422)?.json).toMatchObject({
			problems: [expect.objectContaining({ code: "run_already_owns" })],
		});
		const winner = results.find(({ status }) => status === 200)?.json as {
			data: { task: { ownerAgentId: string } };
		};
		const { ownerAgentId } = winner.data.task;
		const runs = await db.select().from(users).where(eq(users.run, true));
		expect(runs.map(({ id }) => id)).toEqual([ownerAgentId]);
		const [thread] = await db.select().from(threads).where(eq(threads.id, threadId));
		expect(JSON.parse(thread!.participants)).toEqual(["u-founder-run", ownerAgentId]);
		const wakes = await db
			.select()
			.from(inbox)
			.where(and(eq(inbox.objectId, id), eq(inbox.reason, "task_run")));
		expect(wakes.map(({ userId }) => userId)).toEqual([ownerAgentId]);
	});

	test("a concurrent title edit preserves the newly assigned run", async ({
		app,
		db,
		asPerson,
	}) => {
		const teamId = "run-owner-other-edit";
		await seedWorld(db, teamId, asPerson);
		const created = await editTaskRequest(app, { teamId, title: "Before", state: "accepted" });
		expect(created.status).toBe(200);
		const { id } = (created.json as { data: { task: { id: string } } }).data.task;

		const [started, renamed] = await Promise.all([
			editTaskRequest(app, { id, startRun: true }),
			editTaskRequest(app, { id, title: "After" }),
		]);
		expect([started.status, renamed.status]).toEqual([200, 200]);
		const [run] = await db.select().from(users).where(eq(users.run, true));
		const response = await app.request("/api/actions/open_task", {
			method: "POST",
			headers: authHeaders(),
			body: JSON.stringify({ id }),
		});
		expect(await response.json()).toMatchObject({
			ok: true,
			data: { task: { ownerAgentId: run!.id, title: "After" } },
		});
	});

	for (const [name, change, status] of [
		["a field edit keeps the run", { title: "Renamed" }, "active"],
		["done retires the run", { state: "done" }, "retired"],
		["a new owner retires the run", { ownerAgentId: "next-agent" }, "retired"],
	] as const) {
		test(`hand-over of a run's own task: ${name}`, async ({ db, app, asPerson }) => {
			const teamId = "run-owner-retire";
			await seedWorld(db, teamId, asPerson);
			await db.insert(users).values({
				id: "next-agent",
				kind: "ai",
				name: "Next",
				role: "agent",
				status: "active",
				createdAt: NOW,
			});
			await db.insert(userTeams).values({ userId: "next-agent", teamId });
			const started = await editTaskRequest(app, {
				teamId,
				title: "Run-owned task",
				startRun: true,
				state: "accepted",
			});
			const task = (started.json as { data: { task: { id: string; ownerAgentId: string } } }).data
				.task;

			const edited = await editTaskRequest(app, { id: task.id, ...change });

			expect(edited.status).toBe(200);
			const [run] = await db.select().from(users).where(eq(users.id, task.ownerAgentId));
			expect(run?.status).toBe(status);
			const stops = await db
				.select()
				.from(inbox)
				.where(and(eq(inbox.userId, task.ownerAgentId), eq(inbox.reason, "task_stop")));
			expect(stops.map((stop) => stop.objectId)).toEqual(status === "retired" ? [task.id] : []);
		});
	}

	test("startRun + ownerAgentId together is refused (start_run_exclusive)", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "run-owner-exclusive";
		await seedWorld(db, teamId, asPerson);
		// Also need an agent to put in ownerAgentId
		await db.insert(users).values({
			id: "agent-run-exclusive",
			kind: "ai",
			name: "Some Agent",
			role: "builder",
			status: "active",
			createdAt: NOW,
		});

		const res = await editTaskRequest(app, {
			teamId,
			title: "Should fail",
			startRun: true,
			ownerAgentId: "agent-run-exclusive",
		});
		expect(res.status).toBe(422);
		const json = res.json as { problems: Array<{ code: string }> };
		expect(json.problems.some((p) => p.code === "start_run_exclusive")).toBe(true);
	});

	test("assigning a human as owner is refused (owner_not_agent)", async ({ db, app, asPerson }) => {
		const teamId = "run-owner-human";
		await seedWorld(db, teamId, asPerson);

		const res = await editTaskRequest(app, {
			teamId,
			title: "Should fail",
			ownerAgentId: "u-founder-run",
		});
		expect(res.status).toBe(422);
		const json = res.json as { problems: Array<{ code: string }> };
		expect(json.problems.some((p) => p.code === "owner_not_agent")).toBe(true);
	});

	test("a failed startRun handoff rolls back run creation, thread membership, and retirements", async ({
		db,
		eventBus,
		asPerson,
	}) => {
		const teamId = "run-owner-rollback";
		await seedWorld(db, teamId, asPerson);
		const threadId = "run-owner-rollback-thread";
		const taskId = "run-owner-rollback-task";
		await db.insert(users).values([
			{
				id: "named-agent-rb",
				kind: "ai",
				name: "Writer",
				role: "agent",
				status: "active",
				createdAt: NOW,
			},
			{
				id: "next-agent-rb",
				kind: "ai",
				name: "Reviewer",
				role: "agent",
				status: "active",
				createdAt: NOW,
			},
		]);
		await db.insert(userTeams).values([
			{ userId: "named-agent-rb", teamId },
			{ userId: "next-agent-rb", teamId },
		]);
		await db.insert(threads).values({
			id: threadId,
			hostKind: "user",
			hostId: "u-founder-run",
			initiatorId: "u-founder-run",
			participants: JSON.stringify(["u-founder-run", "named-agent-rb"]),
			createdAt: NOW,
			lastActiveAt: NOW,
		});
		await db.insert(tasks).values({
			id: taskId,
			teamId,
			ownerAgentId: "named-agent-rb",
			title: "Rollback startRun",
			state: "in_progress",
			threadId,
			createdAt: NOW,
			updatedAt: NOW,
		});

		const nudged: string[] = [];
		const events: unknown[] = [];
		const offEvents = eventBus.on("*", (event) => events.push(event));
		let rejectNudges = false;
		const edit = buildCoreActions({
			wsPush: (topic) => {
				if (topic.startsWith("user:")) {
					nudged.push(topic);
					if (rejectNudges) throw new Error("test nudge unavailable");
				}
			},
		}).find((action) => action.declaration.name === "edit_task");
		const ctx = { actor: "u-founder-run", db, eventBus, now: NOW };
		try {
			await withInboxFault(
				db,
				sql`NEW.object_id = 'run-owner-rollback-task' AND NEW.reason = 'task_run'`,
				async () => {
					await expect(edit!.run(ctx, { id: taskId, startRun: true })).rejects.toThrow(
						/insert into "inbox"/i,
					);
					expect(await db.select().from(users).where(eq(users.run, true))).toEqual([]);
					const [threadAfterFail] = await db.select().from(threads).where(eq(threads.id, threadId));
					expect(JSON.parse(threadAfterFail!.participants)).toEqual([
						"u-founder-run",
						"named-agent-rb",
					]);
					const [taskAfterFail] = await db.select().from(tasks).where(eq(tasks.id, taskId));
					expect(taskAfterFail?.ownerAgentId).toBe("named-agent-rb");
					expect(
						await db
							.select()
							.from(taskDispatchAttempts)
							.where(eq(taskDispatchAttempts.taskId, taskId)),
					).toEqual([]);
					expect(await db.select().from(inbox).where(eq(inbox.objectId, taskId))).toEqual([]);
					expect(events).toEqual([]);
					expect(nudged).toEqual([]);
				},
			);

			rejectNudges = true;
			const replayed = await edit!.run(ctx, { id: taskId, startRun: true });
			expect(replayed).toMatchObject({ ok: true });
			const runUsers = await db.select().from(users).where(eq(users.run, true));
			expect(runUsers).toHaveLength(1);
			const runId = runUsers[0]!.id;
			const [threadAfterOk] = await db.select().from(threads).where(eq(threads.id, threadId));
			expect(JSON.parse(threadAfterOk!.participants)).toEqual([
				"u-founder-run",
				"named-agent-rb",
				runId,
			]);
			const attempts = await db
				.select()
				.from(taskDispatchAttempts)
				.where(eq(taskDispatchAttempts.taskId, taskId));
			expect(attempts).toHaveLength(1);
			expect(
				await db
					.select()
					.from(inbox)
					.where(and(eq(inbox.userId, "named-agent-rb"), eq(inbox.reason, "task_stop"))),
			).toMatchObject([{ key: `task-stop:${taskId}:${attempts[0]?.id}` }]);
			expect(
				await db
					.select()
					.from(inbox)
					.where(and(eq(inbox.userId, runId), eq(inbox.reason, "task_run"))),
			).toMatchObject([{ key: `task-run:${attempts[0]?.id}`, objectId: taskId }]);
			expect(nudged).toEqual(["user:named-agent-rb", `user:${runId}`]);
			expect(events.length).toBeGreaterThan(0);

			// Handing off from the live run to another agent rolls back retireRun(tx) on wake failure.
			events.length = 0;
			nudged.length = 0;
			await withInboxFault(
				db,
				sql`NEW.object_id = 'run-owner-rollback-task' AND NEW.reason = 'task_run'`,
				async () => {
					await expect(
						edit!.run(ctx, { id: taskId, ownerAgentId: "next-agent-rb" }),
					).rejects.toThrow(/insert into "inbox"/i);
					const [runStillActive] = await db.select().from(users).where(eq(users.id, runId));
					expect(runStillActive?.status).toBe("active");
					expect(events).toEqual([]);
					expect(nudged).toEqual([]);
				},
			);
			expect(await edit!.run(ctx, { id: taskId, ownerAgentId: "next-agent-rb" })).toMatchObject({
				ok: true,
			});
			const [runRetired] = await db.select().from(users).where(eq(users.id, runId));
			expect(runRetired?.status).toBe("retired");
		} finally {
			offEvents();
		}
	});
});

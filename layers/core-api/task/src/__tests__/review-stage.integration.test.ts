import { changes, tasks, teams, threads, users } from "@hyperidle/db";
import { expect, test } from "@hyperidle/db/test-fixtures";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { EventBus } from "@hyperidle/event-bus";
import { eq } from "drizzle-orm";
import { createReviewStage, createTaskActions, type TaskActionsDeps } from "../index.js";

const criterion = {
	id: "criterion",
	what: "Review the result",
	by: "review",
	state: "open",
	how: null,
};

const now = "2026-01-01T00:00:00.000Z";

function unused(): never {
	throw new Error("Unexpected task dependency");
}

test("review approval stages task changes and publishes only after commit", async ({ db }) => {
	await db.insert(teams).values({ id: "team", name: "Team", createdAt: now });
	await db.insert(users).values({
		id: "person",
		kind: "human",
		name: "Reviewer",
		role: "builder",
		status: "active",
		createdAt: now,
	});
	await db.insert(threads).values({
		id: "thread",
		hostKind: "team",
		hostId: "team",
		initiatorId: "person",
		participants: '["person"]',
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: "task",
		teamId: "team",
		threadId: "thread",
		title: "Review me",
		state: "review",
		reviewMessageId: "card",
		doneWhen: JSON.stringify([criterion]),
		createdAt: now,
		updatedAt: now,
	});
	const deps: TaskActionsDeps = {
		changes: {
			appendChange: async (tx, row) => (await tx.insert(changes).values(row).returning())[0]!,
		},
		users: { getUserById: unused, createRun: unused, retireRun: unused },
		stageInboxTell: unused,
		searchDocuments: unused,
		adjustThread: unused,
		openThread: unused,
		addRunToThread: unused,
		listAsksForThreads: unused,
	};
	const eventBus = new EventBus();
	const events: string[] = [];
	eventBus.on("*", (event) => events.push(event.type));
	const ctx = { actor: "person", now, eventBus, db };
	const stage = createReviewStage(deps);
	const read = async () => (await db.select().from(tasks))[0];
	await expect(
		db.transaction(async (tx) => {
			const review = await stage(tx, ctx, "task");
			expect(review.currentId).toBe("card");
			await review.apply("card", "approve", false);
			throw new Error("rollback");
		}),
	).rejects.toThrow("rollback");
	expect(await read()).toMatchObject({ state: "review", reviewMessageId: "card" });
	expect(await db.select().from(changes)).toHaveLength(0);
	const publish = await db.transaction(async (tx) => {
		const review = await stage(tx, ctx, "task");
		expect(await review.apply("earlier-card", "approve", false)).toMatchObject({ ok: true });
		const settled = await review.apply("card", "approve", false);
		expect(settled.ok).toBe(true);
		return settled.ok ? settled.data : () => undefined;
	});
	expect(await read()).toMatchObject({
		state: "done",
		reviewMessageId: null,
		doneWhen: JSON.stringify([{ ...criterion, state: "met" }]),
	});
	expect(await db.select().from(changes)).toHaveLength(1);
	expect(events).toEqual([]);
	publish();
	expect(events).toEqual(["task.changed"]);

	await db.transaction(async (tx) => {
		const review = await stage(tx, ctx, "missing");
		expect(review.currentId).toBeNull();
		expect(await review.apply("card", "approve", false)).toMatchObject({ ok: true });
		expect(await review.apply("card", "submit", false)).toMatchObject({
			ok: false,
			problems: [expect.objectContaining({ code: "not_found" })],
		});
	});
});

test("review stage lifecycle: run retirement, known refusals without throwing, and same-ms stale guard", async ({
	db,
}) => {
	await db.insert(teams).values({ id: "team2", name: "Team 2", createdAt: now });
	await db.insert(users).values([
		{
			id: "person2",
			kind: "human",
			name: "Pat",
			role: "builder",
			status: "active",
			createdAt: now,
		},
		{
			id: "run2",
			kind: "ai",
			name: "Claude for Pat",
			role: "agent",
			status: "active",
			run: true,
			program: "claude",
			createdAt: now,
		},
	]);
	await db.insert(threads).values({
		id: "thread2",
		hostKind: "team",
		hostId: "team2",
		initiatorId: "person2",
		participants: '["person2","run2"]',
		lastActiveAt: now,
		createdAt: now,
	});
	const base = { teamId: "team2", threadId: "thread2", createdAt: now, updatedAt: now };
	await db.insert(tasks).values([
		{ ...base, id: "dep-open", title: "Dep", state: "in_progress", doneWhen: "[]" },
		{
			...base,
			id: "blocked-review",
			title: "Blocked",
			state: "review",
			reviewMessageId: "card-dep",
			dependencies: '["dep-open"]',
			doneWhen: JSON.stringify([criterion]),
		},
		{
			...base,
			id: "owned-review",
			title: "Owned",
			ownerAgentId: "run2",
			state: "review",
			reviewMessageId: "card-owned",
			doneWhen: JSON.stringify([criterion]),
		},
		{
			...base,
			id: "race-task",
			title: "Race",
			state: "review",
			reviewMessageId: "card-race",
			doneWhen: "[]",
		},
	]);
	const retired: string[] = [];
	const stops: string[] = [];
	const nudged: string[] = [];
	let onSearch: (() => Promise<void>) | undefined;
	const deps: TaskActionsDeps = {
		changes: {
			appendChange: async (tx, row) => (await tx.insert(changes).values(row).returning())[0]!,
		},
		users: {
			getUserById: async (exec, id) => (await exec.select().from(users).where(eq(users.id, id)))[0],
			createRun: unused,
			retireRun: async (_tx, id) => {
				retired.push(id);
				return true;
			},
		},
		stageInboxTell: async (_tx, tell) => {
			stops.push(`${tell.reason}:${tell.userId}`);
			return () => nudged.push(tell.key);
		},
		searchDocuments: async () => {
			await onSearch?.();
			return { ok: true, data: [{ id: "doc-1" } as never] };
		},
		adjustThread: unused,
		openThread: unused,
		addRunToThread: async () => ({ ok: true, data: () => undefined }),
		listAsksForThreads: async () => [],
	};
	const ctx = { actor: "person2", now, eventBus: new EventBus(), db };
	const stage = createReviewStage(deps);

	await db.transaction(async (tx) => {
		const review = await stage(tx, ctx, "blocked-review");
		expect(await review.apply("card-dep", "reject", false)).toMatchObject({
			ok: false,
			problems: [expect.objectContaining({ code: "dependency_blocked" })],
		});
	});

	const publish = await db.transaction(async (tx) => {
		const review = await stage(tx, ctx, "owned-review");
		const res = await review.apply("card-owned", "approve", false);
		expect(res.ok).toBe(true);
		return res.ok ? res.data : () => undefined;
	});
	expect(retired).toEqual(["run2"]);
	expect(stops).toEqual(["task_stop:run2"]);
	expect(nudged).toEqual([]);
	publish();
	expect(nudged).toHaveLength(1);

	await db.transaction(async (tx) => {
		const review = await stage(tx, ctx, "owned-review");
		expect(await review.apply("late-card", "submit", false)).toMatchObject({
			ok: false,
			problems: [expect.objectContaining({ code: "invalid_transition" })],
		});
		const sysReview = await stage(tx, { ...ctx, actor: SYSTEM_ACTOR_ID }, "owned-review");
		expect(await sysReview.apply("ship-card", "submit", false)).toMatchObject({ ok: true });
	});

	// Settle at identical `now` after edit_task reads prev and before it acquires the task lock.
	onSearch = async () => {
		await db.transaction(async (tx) => {
			const r = await stage(tx, ctx, "race-task");
			await r.apply("card-race", "reject", false);
		});
	};
	const editTask = createTaskActions(deps).find((a) => a.declaration.name === "edit_task")!;
	expect(
		await editTask.run(ctx, { id: "race-task", startRun: true, sourceDocumentId: "doc-1" }),
	).toMatchObject({ ok: false, problems: [expect.objectContaining({ code: "stale" })] });
	expect((await db.select().from(tasks).where(eq(tasks.id, "race-task")))[0]).toMatchObject({
		state: "in_progress",
		reviewMessageId: null,
	});
});

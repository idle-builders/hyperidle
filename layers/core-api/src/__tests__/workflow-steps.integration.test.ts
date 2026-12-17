/**
 * A workflow's steps, end to end through the real app: a task started on a workflow goes to its
 * first step's who, a review card asks the review step's who, an agent's send-back returns it to
 * the work step, approvals move it on, and a review that keeps sending back asks a person.
 */

import { type HyperIdleDb, inbox, messages, tasks, teams, users, userTeams } from "@hyperidle/db";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { eq } from "drizzle-orm";
import type { Hono } from "hono";
import { describe, expect, test } from "../__testing__/test-fixtures.js";

const NOW = new Date(Date.now() - 60_000).toISOString();
const TEAM = "t-steps";
const PERSON = "u-steps-finn";
const BUILDER = "u-steps-builder";
const REVIEWER = "u-steps-reviewer";
const DEPLOYER = "u-steps-deployer";

type Body = Record<string, unknown>;

async function call(
	app: Hono,
	name: string,
	body: Body,
): Promise<{ ok: boolean; data?: Body; problems?: { code: string }[] }> {
	const res = await app.request(`/api/actions/${name}`, {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	});
	return (await res.json()) as { ok: boolean; data?: Body; problems?: { code: string }[] };
}

async function act(app: Hono, name: string, body: Body): Promise<Body> {
	const json = await call(app, name, body);
	if (!json.ok) throw new Error(`${name} failed: ${JSON.stringify(json)}`);
	return json.data ?? {};
}

async function seed(db: HyperIdleDb): Promise<void> {
	await db.insert(teams).values({ id: TEAM, name: "Product", createdAt: NOW });
	await db
		.insert(users)
		.values([
			{
				id: PERSON,
				kind: "human",
				name: "Finn",
				role: "founder",
				status: "active",
				createdAt: NOW,
			},
			{
				id: BUILDER,
				kind: "ai",
				name: "Builder",
				role: "member",
				status: "active",
				createdAt: NOW,
			},
			{
				id: REVIEWER,
				kind: "ai",
				name: "Reviewer",
				role: "member",
				status: "active",
				createdAt: NOW,
			},
			{
				id: DEPLOYER,
				kind: "ai",
				name: "Deployer",
				role: "member",
				status: "active",
				createdAt: NOW,
			},
			{ id: SYSTEM_ACTOR_ID, name: "HyperIdle", role: "system", status: "active", createdAt: NOW },
		])
		.onConflictDoNothing();
	await db
		.insert(userTeams)
		.values([PERSON, BUILDER, REVIEWER, DEPLOYER].map((userId) => ({ userId, teamId: TEAM })));
}

async function taskRow(db: HyperIdleDb, id: string): Promise<typeof tasks.$inferSelect> {
	const [row] = await db.select().from(tasks).where(eq(tasks.id, id));
	if (!row) throw new Error(`no task ${id}`);
	return row;
}

/** The newest message HyperIdle itself posted in the thread: who it asks. */
async function lastAsk(db: HyperIdleDb, threadId: string): Promise<string | undefined> {
	const rows = await db.select().from(messages).where(eq(messages.threadId, threadId));
	const asks = rows.filter((m) => m.senderId === SYSTEM_ACTOR_ID);
	const last = asks.sort((a, b) => a.createdAt.localeCompare(b.createdAt)).at(-1);
	return last ? (JSON.parse(last.payload) as { text: string }).text : undefined;
}

/** As `who`, send a review card for the task and return its message id. */
async function sendReview(
	app: Hono,
	asPerson: (id: string) => Promise<void>,
	who: string,
	task: { id: string; threadId: string },
): Promise<string> {
	await asPerson(who);
	const sent = await act(app, "send_message", {
		threadId: task.threadId,
		review: { title: "Ready", reasoning: ["Built it"], taskId: task.id },
	});
	return (sent.message as { id: string }).id;
}

async function verdict(
	app: Hono,
	asPerson: (id: string) => Promise<void>,
	who: string,
	threadId: string,
	reviewId: string,
	decision: "approve" | "reject",
): Promise<void> {
	await asPerson(who);
	await act(app, "send_message", {
		threadId,
		verdict: {
			decision,
			resolvesMessageId: reviewId,
			...(decision === "reject" ? { note: "Add a test" } : {}),
		},
	});
}

async function startOnTask(
	app: Hono,
	steps: Body[],
	dependencies?: string[],
): Promise<{ id: string; threadId: string }> {
	const [wf] = (await act(app, "edit_workflow", {
		add: [{ teamId: TEAM, name: "Ship a change", steps }],
	})) as unknown as { id: string }[];
	const made = await act(app, "edit_task", {
		teamId: TEAM,
		title: "Trial dates in UTC",
		dependencies,
	});
	const task = made.task as { id: string; threadId: string };
	await act(app, "edit_task", { id: task.id, workflowId: wf?.id });
	return task;
}

describe("workflow steps", () => {
	test("an agent cannot review its own work step", async ({ db, app, asPerson }) => {
		await seed(db);
		await asPerson(PERSON);
		const made = await call(app, "edit_workflow", {
			add: [
				{
					teamId: TEAM,
					name: "Self review",
					steps: [
						{ who: { type: "agent", agentId: BUILDER } },
						{ who: { type: "agent", agentId: BUILDER }, review: true },
					],
				},
			],
		});
		expect(made.problems?.[0]?.code).toBe("review_own_work");
	});

	test("a step cannot be removed while a task goes through the workflow; after it is done it can", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const steps = [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: DEPLOYER } },
		];
		const task = await startOnTask(app, steps);
		const [wf] = (await act(app, "search_workflows", { teamIds: [TEAM] })) as unknown as {
			id: string;
		}[];
		const shorter = { change: [{ id: wf?.id, steps: steps.slice(0, 1) }] };
		const refused = await call(app, "edit_workflow", shorter);
		await asPerson(BUILDER);
		await act(app, "edit_task", { id: task.id, state: "done" });
		await asPerson(DEPLOYER);
		await act(app, "edit_task", { id: task.id, state: "done" });
		await asPerson(PERSON);
		const allowed = await call(app, "edit_workflow", shorter);
		expect([refused.problems?.[0]?.code, allowed.ok]).toEqual(["workflow_in_use", true]);
	});

	for (const operation of ["remove a step", "make a work step review", "delete the workflow"]) {
		test(`you can ${operation} after the task is killed`, async ({ db, app, asPerson }) => {
			await seed(db);
			await asPerson(PERSON);
			const first = { who: { type: "agent", agentId: BUILDER } };
			const task = await startOnTask(app, [first, { who: { type: "agent", agentId: DEPLOYER } }]);
			const id = (await taskRow(db, task.id)).workflowId;
			const edit =
				operation === "remove a step"
					? { change: [{ id, steps: [first] }] }
					: operation === "make a work step review"
						? {
								change: [
									{
										id,
										steps: [first, { who: { type: "agent", agentId: DEPLOYER }, review: true }],
									},
								],
							}
						: { remove: [id] };

			const refused = await call(app, "edit_workflow", edit);
			expect(refused.problems?.[0]?.code).toBe("workflow_in_use");
			await act(app, "edit_task", { id: task.id, state: "killed" });
			const allowed = await call(app, "edit_workflow", edit);
			expect(allowed.ok).toBe(true);
		});
	}

	test("two completions of the same task version dispatch the next step once", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		await asPerson(BUILDER);
		const version = (await taskRow(db, task.id)).updatedAt;
		const complete = () => call(app, "edit_task", { id: task.id, state: "done", version });
		const replies = await Promise.all([complete(), complete()]);
		expect(replies.map((reply) => reply.ok).sort()).toEqual([false, true]);
		const deliveries = await db.select().from(inbox).where(eq(inbox.userId, DEPLOYER));
		expect(deliveries.filter((row) => row.reason === "task_run")).toHaveLength(1);
	});

	test("finishing a blocked work step wakes the next worker", async ({ db, app, asPerson }) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		await asPerson(BUILDER);
		await act(app, "edit_task", { id: task.id, state: "in_progress" });
		await act(app, "edit_task", { id: task.id, state: "blocked" });
		await act(app, "edit_task", { id: task.id, state: "done" });

		const row = await taskRow(db, task.id);
		expect([row.ownerAgentId, row.state, row.workflowStep]).toEqual([DEPLOYER, "in_progress", 1]);
		const deliveries = await db.select().from(inbox).where(eq(inbox.userId, DEPLOYER));
		expect(deliveries.map(({ reason, objectId }) => [reason, objectId])).toContainEqual([
			"task_run",
			task.id,
		]);
	});

	test("build, an agent's review sends back once then passes, a person approves, a named agent finishes", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
			{ who: { type: "person", userId: PERSON }, review: true },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		const at = async () => {
			const row = await taskRow(db, task.id);
			return [row.ownerAgentId, row.state, row.workflowStep, row.workflowRound];
		};
		expect(await at()).toEqual([BUILDER, "accepted", 0, 0]);

		// The builder cannot skip the review.
		await asPerson(BUILDER);
		await act(app, "edit_task", { id: task.id, state: "in_progress" });
		const skipped = await call(app, "edit_task", { id: task.id, state: "done" });
		expect(skipped.problems?.[0]?.code).toBe("workflow_review_next");

		const first = await sendReview(app, asPerson, BUILDER, task);
		expect(await at()).toEqual([BUILDER, "review", 1, 0]);
		// Nor hand the task to its reviewer: the steps decide who has it.
		await asPerson(BUILDER);
		const handed = await call(app, "edit_task", { id: task.id, ownerAgentId: REVIEWER });
		expect(handed.problems?.[0]?.code).toBe("workflow_owner");
		expect(await lastAsk(db, task.threadId)).toMatch(/^@Reviewer Step 2 of 4/);

		await verdict(app, asPerson, REVIEWER, task.threadId, first, "reject");
		expect(await at()).toEqual([BUILDER, "in_progress", 0, 1]);

		const second = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, REVIEWER, task.threadId, second, "approve");
		expect(await at()).toEqual([BUILDER, "in_progress", 2, 1]);

		// Next the person reviews: finishing still needs a card.
		await asPerson(BUILDER);
		expect((await call(app, "edit_task", { id: task.id, state: "done" })).problems?.[0]?.code).toBe(
			"workflow_review_next",
		);
		const third = await sendReview(app, asPerson, BUILDER, task);
		expect(await lastAsk(db, task.threadId)).toMatch(/^@Finn Step 3 of 4/);
		// An agent may not decide a person's review.
		await asPerson(REVIEWER);
		const agentTried = await call(app, "send_message", {
			threadId: task.threadId,
			verdict: { decision: "approve", resolvesMessageId: third },
		});
		expect(agentTried.problems?.[0]?.code).toBe("verdict_not_human");

		await verdict(app, asPerson, PERSON, task.threadId, third, "approve");
		expect(await at()).toEqual([DEPLOYER, "in_progress", 3, 0]);

		await asPerson(DEPLOYER);
		await act(app, "edit_task", { id: task.id, state: "done" });
		expect(await at()).toEqual([DEPLOYER, "done", 3, 0]);
	});

	test("send-backs count across a work step's reviews: a later review at its cap asks a person", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(BUILDER);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
			{ who: { type: "agent", agentId: DEPLOYER }, review: true, rounds: 1 },
		]);
		const first = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, REVIEWER, task.threadId, first, "approve");
		const second = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, DEPLOYER, task.threadId, second, "reject");
		const third = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, REVIEWER, task.threadId, third, "approve");
		await sendReview(app, asPerson, BUILDER, task);
		expect(await lastAsk(db, task.threadId)).toMatch(
			/^@Finn This was sent back 1 times\. A person needs to decide/,
		);
	});

	test("starting a workflow on a stuck task puts its first step to work", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const [wf] = (await act(app, "edit_workflow", {
			add: [
				{
					teamId: TEAM,
					name: "Ship a change",
					steps: [{ who: { type: "agent", agentId: BUILDER } }],
				},
			],
		})) as unknown as { id: string }[];
		const made = await act(app, "edit_task", {
			teamId: TEAM,
			title: "Stuck",
			ownerAgentId: DEPLOYER,
			state: "accepted",
		});
		const id = (made.task as { id: string }).id;
		await asPerson(DEPLOYER);
		await act(app, "edit_task", { id, state: "in_progress" });
		await act(app, "edit_task", { id, state: "blocked" });
		await asPerson(PERSON);
		await act(app, "edit_task", { id, workflowId: wf?.id });
		const row = await taskRow(db, id);
		expect([row.ownerAgentId, row.state]).toEqual([BUILDER, "in_progress"]);
		const deliveries = await db.select().from(inbox).where(eq(inbox.userId, BUILDER));
		expect(deliveries.map((d) => d.reason)).toContain("task_run");
	});

	test.for([{ decision: "reject", state: "in_progress", step: 0, round: 1 }] as const)(
		"handles $decision after the task gained an unfinished dependency",
		async ({ decision, state, step, round }, { db, app, asPerson }) => {
			await seed(db);
			await asPerson(PERSON);
			const task = await startOnTask(app, [
				{ who: { type: "agent", agentId: BUILDER } },
				{ who: { type: "agent", agentId: REVIEWER }, review: true },
				{ who: { type: "agent", agentId: DEPLOYER } },
			]);
			const blocker = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
			await asPerson(BUILDER);
			await act(app, "edit_task", { id: task.id, state: "in_progress" });
			await act(app, "edit_task", {
				id: task.id,
				dependencies: [(blocker.task as { id: string }).id],
			});
			const card = await sendReview(app, asPerson, BUILDER, task);
			await verdict(app, asPerson, REVIEWER, task.threadId, card, decision);
			const row = await taskRow(db, task.id);
			expect([row.ownerAgentId, row.state, row.workflowStep, row.workflowRound]).toEqual([
				BUILDER,
				state,
				step,
				round,
			]);
			const deliveries = await db.select().from(inbox).where(eq(inbox.userId, BUILDER));
			expect(deliveries).toContainEqual(
				expect.objectContaining({ reason: "review_answered", objectId: card }),
			);
		},
	);

	test("an approval leading to a second review is carried on despite an unfinished dependency", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
			{ who: { type: "person", userId: PERSON }, review: true },
		]);
		const made = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
		const card = await sendReview(app, asPerson, BUILDER, task);
		await asPerson(PERSON);
		await act(app, "edit_task", { id: task.id, dependencies: [(made.task as { id: string }).id] });
		await verdict(app, asPerson, REVIEWER, task.threadId, card, "approve");
		const row = await taskRow(db, task.id);
		expect([row.ownerAgentId, row.state, row.workflowStep]).toEqual([BUILDER, "in_progress", 2]);
	});

	test("an approval with an unfinished dependency holds the next worker until it finishes", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		const made = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
		const blocker = (made.task as { id: string }).id;
		// The dependency arrives while the task waits on its review, as it can in real use.
		const card = await sendReview(app, asPerson, BUILDER, task);
		await asPerson(PERSON);
		await act(app, "edit_task", { id: task.id, dependencies: [blocker] });
		expect((await taskRow(db, task.id)).state).toBe("review");
		await verdict(app, asPerson, REVIEWER, task.threadId, card, "approve");
		const held = await taskRow(db, task.id);
		expect([held.ownerAgentId, held.state, held.workflowStep]).toEqual([DEPLOYER, "hold", 2]);
		const stops = await db.select().from(inbox).where(eq(inbox.userId, BUILDER));
		expect(stops.map((d) => [d.reason, d.objectId])).toContainEqual(["task_stop", task.id]);
		const before = await db.select().from(inbox).where(eq(inbox.userId, DEPLOYER));
		expect(before.map((d) => [d.reason, d.objectId])).not.toContainEqual(["task_run", task.id]);

		await asPerson(PERSON);
		await act(app, "edit_task", { id: blocker, state: "done" });
		await expect.poll(async () => (await taskRow(db, task.id)).state).toBe("accepted");
		await expect
			.poll(async () => {
				const deliveries = await db.select().from(inbox).where(eq(inbox.userId, DEPLOYER));
				return deliveries.map((d) => [d.reason, d.objectId]);
			})
			.toContainEqual(["task_run", task.id]);
	});

	test("starting a workflow by hand with a dependency waits and wakes its first worker", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const made = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
		const blocker = (made.task as { id: string }).id;
		const task = await startOnTask(app, [{ who: { type: "agent", agentId: BUILDER } }], [blocker]);
		const held = await taskRow(db, task.id);
		expect([held.ownerAgentId, held.state, held.workflowStep]).toEqual([BUILDER, "hold", 0]);
		const deliveries = () => db.select().from(inbox).where(eq(inbox.userId, BUILDER));
		expect(await deliveries()).not.toContainEqual(expect.objectContaining({ reason: "task_run" }));
		await act(app, "edit_task", { id: blocker, state: "done" });
		await expect
			.poll(deliveries)
			.toContainEqual(expect.objectContaining({ reason: "task_run", objectId: task.id }));
		expect((await taskRow(db, task.id)).state).toBe("accepted");
	});

	test.for([
		{ clearsBy: "finishing", program: true, paused: false },
		{ clearsBy: "killing", program: false, paused: false },
		{ clearsBy: "killing while paused", program: false, paused: true },
		{ clearsBy: "removing", program: false, paused: false },
	] as const)(
		"a held workflow wakes its next worker after $clearsBy the dependency",
		async ({ clearsBy, program, paused }, { db, app, asPerson }) => {
			await seed(db);
			await asPerson(PERSON);
			const made = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
			const blocker = (made.task as { id: string }).id;
			const task = await startOnTask(app, [
				{ who: { type: "agent", agentId: BUILDER } },
				{ who: { type: "agent", agentId: REVIEWER }, review: true },
				{
					who: program
						? { type: "program", program: "codex" }
						: { type: "agent", agentId: DEPLOYER },
				},
				{ who: { type: "person", userId: PERSON }, review: true },
			]);
			const card = await sendReview(app, asPerson, BUILDER, task);
			await asPerson(PERSON);
			await act(app, "edit_task", { id: task.id, dependencies: [blocker] });
			await verdict(app, asPerson, REVIEWER, task.threadId, card, "approve");
			const held = await taskRow(db, task.id);
			expect([held.state, held.workflowStep]).toEqual(["hold", 2]);
			const ownerId = held.ownerAgentId ?? "";
			const [owner] = await db.select().from(users).where(eq(users.id, ownerId));
			expect([owner?.run, owner?.program]).toEqual(program ? [true, "codex"] : [false, null]);
			const deliveries = () => db.select().from(inbox).where(eq(inbox.userId, ownerId));
			expect(await deliveries()).not.toContainEqual(
				expect.objectContaining({ reason: "task_run" }),
			);

			await asPerson(PERSON);
			if (paused) await act(app, "edit_task", { id: task.id, paused: "hold" });
			if (clearsBy === "removing") {
				await act(app, "edit_task", { id: task.id, dependencies: null });
			} else {
				await act(app, "edit_task", {
					id: blocker,
					state: clearsBy === "finishing" ? "done" : "killed",
				});
			}
			const beforeResume = await taskRow(db, task.id);
			expect([beforeResume.paused, beforeResume.state]).toEqual(
				paused ? ["hold", "hold"] : [null, expect.stringMatching(/^(hold|accepted)$/)],
			);
			if (paused) await act(app, "edit_task", { id: task.id, paused: null });
			await expect
				.poll(deliveries)
				.toContainEqual(expect.objectContaining({ reason: "task_run", objectId: task.id }));
			expect((await taskRow(db, task.id)).state).toBe("accepted");

			const nextCard = await sendReview(app, asPerson, ownerId, task);
			expect(await lastAsk(db, task.threadId)).toMatch(/^@Finn Step 4 of 4/);
			await verdict(app, asPerson, PERSON, task.threadId, nextCard, "approve");
			expect((await taskRow(db, task.id)).state).toBe("done");
		},
	);

	test.for(["in a subtree", "at the same time"] as const)(
		"a workflow waits for surviving dependencies after blockers are killed %s",
		async (kill, { db, app, asPerson }) => {
			await seed(db);
			await asPerson(PERSON);
			const root = await act(app, "edit_task", { teamId: TEAM, title: "Obsolete blocker" });
			const rootId = (root.task as { id: string }).id;
			const child = await act(app, "edit_task", {
				teamId: TEAM,
				parentTaskId: kill === "in a subtree" ? rootId : undefined,
				title: "Obsolete part",
			});
			const childId = (child.task as { id: string }).id;
			const other = await act(app, "edit_task", { teamId: TEAM, title: "Still needed" });
			const otherId = (other.task as { id: string }).id;
			const task = await startOnTask(app, [
				{ who: { type: "agent", agentId: BUILDER } },
				{ who: { type: "agent", agentId: REVIEWER }, review: true },
				{ who: { type: "agent", agentId: DEPLOYER } },
			]);
			const card = await sendReview(app, asPerson, BUILDER, task);
			await asPerson(PERSON);
			await act(app, "edit_task", {
				id: task.id,
				dependencies: [rootId, childId, otherId],
			});
			await verdict(app, asPerson, REVIEWER, task.threadId, card, "approve");
			await asPerson(PERSON);
			const killTask = (id: string) => act(app, "edit_task", { id, state: "killed" });
			await Promise.all(
				kill === "in a subtree" ? [killTask(rootId)] : [killTask(rootId), killTask(childId)],
			);
			const held = await taskRow(db, task.id);
			expect([held.state, held.dependencies]).toEqual(["hold", JSON.stringify([otherId])]);
			await act(app, "edit_task", { id: otherId, state: "done" });
			await expect.poll(async () => (await taskRow(db, task.id)).state).toBe("accepted");
		},
	);

	test.for(["the task thread", "another thread"] as const)(
		"an approval in %s hands a private task to a fresh run once its dependency finishes",
		async (reviewIn, { db, app, asPerson }) => {
			await seed(db);
			await asPerson(PERSON);
			const { thread } = await act(app, "adjust_thread", {
				host: { kind: "user", id: PERSON },
				members: [PERSON, BUILDER],
			});
			const threadId = (thread as { id: string }).id;
			const elsewhere = reviewIn === "another thread";
			const who = elsewhere
				? { type: "agent", agentId: REVIEWER }
				: { type: "person", userId: PERSON };
			const [workflow] = (await act(app, "edit_workflow", {
				add: [
					{
						teamId: TEAM,
						name: "Ship privately",
						steps: [
							{ who: { type: "agent", agentId: BUILDER } },
							{ who, review: true },
							{ who: { type: "program", program: "codex" } },
						],
					},
				],
			})) as unknown as { id: string }[];
			const made = await act(app, "edit_task", {
				threadId,
				teamId: TEAM,
				title: "Private workflow",
				workflowId: workflow?.id,
			});
			const task = { id: (made.task as { id: string }).id, threadId };
			const reviewThread = elsewhere
				? ((
						await act(app, "adjust_thread", {
							host: { kind: "team", id: TEAM },
							members: [PERSON, BUILDER, REVIEWER],
						})
					).thread as { id: string })
				: { id: threadId };
			const card = await sendReview(app, asPerson, BUILDER, { ...task, threadId: reviewThread.id });
			await asPerson(PERSON);
			const blocker = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
			const blockerId = (blocker.task as { id: string }).id;
			await act(app, "edit_task", { id: task.id, dependencies: [blockerId] });
			await verdict(app, asPerson, elsewhere ? REVIEWER : PERSON, reviewThread.id, card, "approve");
			const held = await taskRow(db, task.id);
			expect([held.state, held.workflowStep]).toEqual(["hold", 2]);
			const [run] = await db
				.select()
				.from(users)
				.where(eq(users.id, held.ownerAgentId ?? ""));
			expect([run?.program, run?.ownerUserId]).toEqual(["codex", null]);
			await asPerson(PERSON);
			await act(app, "edit_task", { id: blockerId, state: "done" });
			await expect
				.poll(async () =>
					db
						.select()
						.from(inbox)
						.where(eq(inbox.userId, held.ownerAgentId ?? "")),
				)
				.toContainEqual(expect.objectContaining({ reason: "task_run", objectId: task.id }));
		},
	);

	test("a verdict on a card the task no longer waits on is only a reply", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		const older = await sendReview(app, asPerson, BUILDER, task);
		const first = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, REVIEWER, task.threadId, first, "reject");
		await sendReview(app, asPerson, BUILDER, task);
		await asPerson(REVIEWER);
		const late = await call(app, "send_message", {
			threadId: task.threadId,
			verdict: { decision: "approve", resolvesMessageId: older },
		});
		expect(late.ok).toBe(true);
		const row = await taskRow(db, task.id);
		expect([row.ownerAgentId, row.state, row.workflowStep]).toEqual([BUILDER, "review", 1]);
	});

	test.for([
		["fixing a typo in an older card keeps the newer one current", "review", 1],
		["turning the current card into plain text puts the task back to work", "in_progress", 1],
	] as const)("%s", async ([, state, step], { db, app, asPerson }) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
		]);
		const older = await sendReview(app, asPerson, BUILDER, task);
		const current = await sendReview(app, asPerson, BUILDER, task);
		await asPerson(BUILDER);
		await act(
			app,
			"send_message",
			state === "review"
				? {
						threadId: task.threadId,
						messageId: older,
						review: { title: "Ready (typo fixed)", reasoning: ["Built it"], taskId: task.id },
					}
				: { threadId: task.threadId, messageId: current, text: "Never mind" },
		);
		const row = await taskRow(db, task.id);
		expect([row.state, row.workflowStep, row.reviewMessageId]).toEqual([
			state,
			step,
			state === "review" ? current : null,
		]);
	});

	test("an edited card keeps its task and still takes the verdict", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
		]);
		const card = await sendReview(app, asPerson, BUILDER, task);
		await asPerson(BUILDER);
		await act(app, "send_message", {
			threadId: task.threadId,
			messageId: card,
			review: { title: "Ready (typo fixed)", reasoning: ["Built it"] },
		});
		await verdict(app, asPerson, REVIEWER, task.threadId, card, "reject");
		const row = await taskRow(db, task.id);
		expect([row.state, row.workflowStep, row.workflowRound]).toEqual(["in_progress", 0, 1]);
	});

	test("a review that keeps sending back asks a person, who decides", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true, rounds: 1 },
		]);
		await act(app, "edit_task", {
			id: task.id,
			doneWhen: [
				{
					id: "review-tests",
					what: "Tests cover the change",
					by: "review",
					state: "open",
					how: null,
				},
			],
		});
		const first = await sendReview(app, asPerson, BUILDER, task);
		await verdict(app, asPerson, REVIEWER, task.threadId, first, "reject");

		const second = await sendReview(app, asPerson, BUILDER, task);
		expect(await lastAsk(db, task.threadId)).toMatch(
			/^@Finn This was sent back 1 times\. A person needs to decide/,
		);
		await asPerson(REVIEWER);
		const agentTried = await call(app, "send_message", {
			threadId: task.threadId,
			verdict: { decision: "approve", resolvesMessageId: second },
		});
		expect(agentTried.problems?.[0]?.code).toBe("verdict_not_human");

		await asPerson(PERSON);
		const blocker = await act(app, "edit_task", { teamId: TEAM, title: "Unfinished" });
		await act(app, "edit_task", {
			id: task.id,
			dependencies: [(blocker.task as { id: string }).id],
		});

		await verdict(app, asPerson, PERSON, task.threadId, second, "approve");
		const closed = await taskRow(db, task.id);
		expect(closed.state).toBe("done");
		expect(JSON.parse(closed.doneWhen)).toMatchObject([{ id: "review-tests", state: "met" }]);
	});

	test("a review card on a killed task does not start a reviewer", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "program", program: "codex" }, review: true },
		]);
		await act(app, "edit_task", { id: task.id, state: "killed" });
		await sendReview(app, asPerson, BUILDER, task);
		const row = await taskRow(db, task.id);
		expect([row.state, row.workflowStep]).toEqual(["killed", 0]);
		expect(await lastAsk(db, task.threadId)).toBeUndefined();
	});

	test("a workflow asks the reviewer in the conversation containing the card", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "agent", agentId: BUILDER } },
			{ who: { type: "agent", agentId: REVIEWER }, review: true },
		]);
		await asPerson(BUILDER);
		const { thread } = await act(app, "adjust_thread", {
			host: { kind: "team", id: TEAM },
			members: [BUILDER],
		});
		const threadId = (thread as { id: string }).id;
		const reviewId = await sendReview(app, asPerson, BUILDER, { ...task, threadId });
		expect(await lastAsk(db, threadId)).toMatch(/^@Reviewer Step 2 of 2/);
		await verdict(app, asPerson, REVIEWER, threadId, reviewId, "approve");
		expect((await taskRow(db, task.id)).state).toBe("done");
	});

	test("Claude builds, Codex reviews, a person approves, and Deployer finishes", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const task = await startOnTask(app, [
			{ who: { type: "program", program: "claude" } },
			{ who: { type: "program", program: "codex" }, review: true },
			{ who: { type: "person", userId: PERSON }, review: true },
			{ who: { type: "agent", agentId: DEPLOYER } },
		]);
		const row = await taskRow(db, task.id);
		const [owner] = await db
			.select()
			.from(users)
			.where(eq(users.id, row.ownerAgentId ?? ""));
		expect([owner?.run, owner?.program]).toEqual([true, "claude"]);

		const codexCard = await sendReview(app, asPerson, owner?.id ?? "", task);
		expect(await lastAsk(db, task.threadId)).toMatch(/^@codex\/review Step 2 of 4/);
		const reviewers = await db.select().from(users).where(eq(users.program, "codex"));
		expect(reviewers.map((u) => [u.run, u.discipline, u.status])).toEqual([
			[true, "review", "active"],
		]);
		await verdict(app, asPerson, reviewers[0]?.id ?? "", task.threadId, codexCard, "approve");
		const personCard = await sendReview(app, asPerson, owner?.id ?? "", task);
		expect(await lastAsk(db, task.threadId)).toMatch(/^@Finn Step 3 of 4/);
		await verdict(app, asPerson, PERSON, task.threadId, personCard, "approve");
		const delivery = await taskRow(db, task.id);
		expect([delivery.ownerAgentId, delivery.workflowStep]).toEqual([DEPLOYER, 3]);
		await asPerson(DEPLOYER);
		await act(app, "edit_task", { id: task.id, state: "done" });
		expect((await taskRow(db, task.id)).state).toBe("done");
	});
});

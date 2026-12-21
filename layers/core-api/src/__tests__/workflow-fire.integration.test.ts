/**
 * An event workflow, end to end through the real app: `edit_workflow` saves it, a real
 * `edit_task` change fires it, and the firing creates a real task for the step's agent —
 * only for its own team, only on the state it filters for, and never on its own task.
 */

import { type HyperIdleDb, messages, tasks, teams, users, userTeams } from "@hyperidle/db";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { eq } from "drizzle-orm";
import type { Hono } from "hono";
import { describe, expect, test } from "../__testing__/test-fixtures.js";

const NOW = new Date(Date.now() - 60_000).toISOString();
const FOUNDER = "u-wf-founder";
const AGENT = "u-wf-retro";
const CHECKER = "u-wf-checker";

async function act(
	app: Hono,
	name: string,
	body: Record<string, unknown>,
): Promise<Record<string, unknown>> {
	const res = await app.request(`/api/actions/${name}`, {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	});
	const json = (await res.json()) as { ok: boolean; data?: Record<string, unknown> };
	if (!json.ok) throw new Error(`${name} failed: ${JSON.stringify(json)}`);
	return json.data ?? {};
}

async function seed(db: HyperIdleDb): Promise<void> {
	await db.insert(teams).values([
		{ id: "t-wf-a", name: "Team A", createdAt: NOW },
		{ id: "t-wf-b", name: "Team B", createdAt: NOW },
	]);
	await db
		.insert(users)
		.values([
			{
				id: FOUNDER,
				kind: "human",
				name: "Founder",
				role: "founder",
				status: "active",
				createdAt: NOW,
			},
			{ id: AGENT, kind: "ai", name: "Retro", role: "member", status: "active", createdAt: NOW },
			{ id: SYSTEM_ACTOR_ID, name: "HyperIdle", role: "system", status: "active", createdAt: NOW },
		])
		.onConflictDoNothing();
	await db.insert(userTeams).values([
		{ userId: FOUNDER, teamId: "t-wf-a" },
		{ userId: FOUNDER, teamId: "t-wf-b" },
		{ userId: AGENT, teamId: "t-wf-a" },
	]);
}

async function workflowTasks(db: HyperIdleDb): Promise<(typeof tasks.$inferSelect)[]> {
	return db.select().from(tasks).where(eq(tasks.title, "Write the retro"));
}

async function settle(): Promise<void> {
	await new Promise((r) => setTimeout(r, 400));
}

async function makeTask(app: Hono, teamId: string, title: string): Promise<string> {
	const data = await act(app, "edit_task", { teamId, title });
	return (data.task as { id: string }).id;
}

describe("event workflow", () => {
	test("a task reaching done in its team starts one task for the agent, and its own task never re-fires it", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					steps: [
						{
							who: { type: "agent", agentId: AGENT },
							event: "task.changed",
							filter: { state: "done" },
							prompt: "Write down what we learned.",
						},
					],
				},
			],
		});

		const inA = await makeTask(app, "t-wf-a", "Ship the thing");
		const inB = await makeTask(app, "t-wf-b", "Other team's thing");
		await act(app, "edit_task", { id: inA, title: "Ship the thing, renamed" });
		await act(app, "edit_task", { id: inB, state: "done" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(0);

		await act(app, "edit_task", { id: inA, state: "done" });
		await settle();
		const fired = await workflowTasks(db);
		expect(fired.map((t) => [t.teamId, t.ownerAgentId, t.state, t.startedBy])).toEqual([
			["t-wf-a", AGENT, "accepted", SYSTEM_ACTOR_ID],
		]);
		expect(fired[0]?.description).toContain("Write down what we learned.");
		expect(fired[0]?.description).toContain(`task.changed on task ${inA}`);

		await act(app, "edit_task", { id: fired[0]?.id, state: "done" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(1);

		const legacyTask = await makeTask(app, "t-wf-a", "Started by hand before the migration");
		await db
			.update(tasks)
			.set({ workflowId: fired[0]?.workflowId })
			.where(eq(tasks.id, legacyTask));
		await act(app, "edit_task", { id: legacyTask, state: "done" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(1);
	});

	test("a paused workflow does not fire", async ({ db, app, asPerson }) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					paused: true,
					steps: [
						{
							who: { type: "agent", agentId: AGENT },
							event: "task.changed",
							filter: { state: "done" },
						},
					],
				},
			],
		});
		const inA = await makeTask(app, "t-wf-a", "Ship the thing");
		await act(app, "edit_task", { id: inA, state: "done" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(0);
	});

	test("a step's prompt is its own document, read back on the step", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		const [made] = (await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					steps: [
						{ who: { type: "agent", agentId: AGENT }, prompt: "Write down what we learned." },
					],
				},
			],
		})) as unknown as { steps: { prompt: string; documentId: string | null }[] }[];
		const [found] = (await act(app, "search_workflows", { agentId: AGENT })) as unknown as {
			steps: { prompt: string; documentId: string | null }[];
		}[];
		expect(found?.steps.map((s) => [s.prompt, s.documentId])).toEqual([
			["Write down what we learned.", made?.steps[0]?.documentId],
		]);
		expect(typeof made?.steps[0]?.documentId).toBe("string");
	});

	test("a removed step's id cannot pick up its old prompt in another workflow", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		const step = { id: "daily-step", who: { type: "agent", agentId: AGENT } };
		const [made] = (await act(app, "edit_workflow", {
			add: [
				{ teamId: "t-wf-a", name: "Daily", steps: [{ ...step, prompt: "Read Team A's notes." }] },
			],
		})) as unknown as { id: string }[];
		await act(app, "edit_workflow", { remove: [made?.id] });
		const response = await app.request("/api/actions/edit_workflow", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ add: [{ teamId: "t-wf-b", name: "Daily", steps: [step] }] }),
		});
		expect(await response.json()).toMatchObject({
			ok: false,
			problems: [{ code: "duplicate_step" }],
		});
	});

	test("a thread.created workflow fires once for its team's new thread, never for its own task's", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					steps: [{ who: { type: "agent", agentId: AGENT }, event: "thread.created" }],
				},
			],
		});
		await act(app, "adjust_thread", { host: { kind: "team", id: "t-wf-a" }, title: "Plans" });
		await settle();
		await settle();
		expect(await workflowTasks(db)).toHaveLength(1);
	});

	test("a message fires only a workflow whose team can see the thread", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					steps: [{ who: { type: "agent", agentId: AGENT }, event: "thread.message" }],
				},
			],
		});
		const inThread = async (teamId: string): Promise<string> => {
			const data = await act(app, "adjust_thread", { host: { kind: "team", id: teamId } });
			return (data.thread as { id: string }).id;
		};
		const doc = await act(app, "edit_document", {
			title: "Notes",
			body: "x",
			format: "markdown",
			scopeKind: "team",
			scopeId: "t-wf-a",
		});
		const id = (doc.document as { id: string }).id;
		const conversation = await act(app, "adjust_thread", { host: { kind: "document", id } });
		const threadId = (conversation.thread as { id: string }).id;
		const threadB = await inThread("t-wf-b");
		const threadA = await inThread("t-wf-a");
		await act(app, "edit_task", {
			teamId: "t-wf-a",
			title: "Work discussed in B",
			threadId: threadB,
		});
		await act(app, "send_message", { threadId: threadB, text: "other team" });
		await act(app, "send_message", { recipients: [AGENT], text: "just between us" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(0);

		await act(app, "send_message", { threadId: threadA, text: "our team" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(1);
		await act(app, "send_message", { threadId, text: "shared notes" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(2);
		await act(app, "edit_document", { id, scopeKind: "user" });
		await act(app, "send_message", { threadId, text: "private notes" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(2);
	});

	test("user changes fire workflows for the changed user's teams", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-b",
					name: "Write the retro",
					steps: [{ who: { type: "agent", agentId: AGENT }, event: "user.changed" }],
				},
			],
		});

		await act(app, "edit_user", { id: AGENT, name: "Agent in A" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(0);

		await act(app, "edit_user", { id: FOUNDER, name: "Founder in both teams" });
		await settle();
		expect((await workflowTasks(db)).map((task) => task.teamId)).toEqual(["t-wf-b"]);
	});

	test("steps chain on each other's tasks: step 2 when step 1's task is done, back to step 1 when step 2's is stopped", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await db.insert(users).values({
			id: CHECKER,
			kind: "ai",
			name: "Checker",
			role: "member",
			status: "active",
			createdAt: NOW,
		});
		await db.insert(userTeams).values({ userId: CHECKER, teamId: "t-wf-a" });
		await asPerson(FOUNDER);
		const [wf] = (await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Ship",
					steps: [
						{
							id: "build",
							who: { type: "agent", agentId: AGENT },
							event: "task.changed",
							filter: { step: "check", state: "killed" },
						},
						{
							id: "check",
							who: { type: "agent", agentId: CHECKER },
							event: "task.changed",
							filter: { step: "build", state: "done" },
						},
					],
				},
			],
		})) as unknown as { id: string }[];
		const chain = async () =>
			(
				await db
					.select()
					.from(tasks)
					.where(eq(tasks.workflowId, wf?.id ?? ""))
			).sort((a, b) => a.createdAt.localeCompare(b.createdAt));

		await act(app, "edit_workflow", { run: ["build"] });
		const [first] = await chain();
		await act(app, "edit_task", { id: first?.id, state: "done" });
		await settle();
		const second = (await chain())[1];
		await act(app, "edit_task", { id: second?.id, state: "killed" });
		await settle();

		expect((await chain()).map((x) => [x.workflowStepId, x.ownerAgentId, x.startedBy])).toEqual([
			["build", AGENT, SYSTEM_ACTOR_ID],
			["check", CHECKER, SYSTEM_ACTOR_ID],
			["build", AGENT, SYSTEM_ACTOR_ID],
		]);
	});

	test("a person's step makes a task with no agent and tells them in its conversation", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await db.insert(users).values({
			id: "a-first-founder",
			kind: "human",
			name: "Founder",
			role: "member",
			status: "active",
			createdAt: NOW,
		});
		await asPerson(FOUNDER);
		const [wf] = (await act(app, "edit_workflow", {
			add: [
				{ teamId: "t-wf-a", name: "Look", steps: [{ who: { type: "person", userId: FOUNDER } }] },
			],
		})) as unknown as { id: string; steps: { id: string }[] }[];
		await act(app, "edit_workflow", { run: [wf?.steps[0]?.id ?? ""] });
		const [made] = await db
			.select()
			.from(tasks)
			.where(eq(tasks.workflowId, wf?.id ?? ""));
		const said = await db
			.select()
			.from(messages)
			.where(eq(messages.threadId, made?.threadId ?? ""));
		expect([
			made?.ownerAgentId,
			said.map((m) => (JSON.parse(m.payload) as { refs?: { identityId: string }[] }).refs),
		]).toEqual([
			null,
			[[{ kind: "mention", identityId: FOUNDER, displayName: "Founder", sourceText: "@Founder" }]],
		]);
	});

	test("what a workflow's own worker changes never starts that workflow again; someone else's change does", async ({
		db,
		app,
		asPerson,
		eventBus,
	}) => {
		await seed(db);
		await asPerson(FOUNDER);
		const [wf] = (await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Docs",
					steps: [
						{ id: "work", who: { type: "program", program: "codex" } },
						{ id: "tidy", who: { type: "agent", agentId: AGENT }, event: "document.created" },
					],
				},
			],
		})) as unknown as { id: string }[];
		await act(app, "edit_workflow", { run: ["work"] });
		const [work] = await db
			.select()
			.from(tasks)
			.where(eq(tasks.workflowId, wf?.id ?? ""));
		if (!work?.ownerAgentId) throw new Error("The program step did not start a run");
		const write = async () =>
			act(app, "edit_document", {
				title: "Notes",
				body: "x",
				format: "markdown",
				scopeKind: "team",
				scopeId: "t-wf-a",
			});
		await asPerson(work.ownerAgentId);
		const workerWrite = new Promise<import("@hyperidle/event-bus").ObjectChangeEvent>((resolve) => {
			const off = eventBus.on("document.created", (event) => {
				off();
				resolve(event);
			});
		});
		await write();
		const event = await workerWrite;
		await settle();

		await asPerson(FOUNDER);
		await act(app, "edit_task", { id: work.id, state: "done" });
		// The event handler may get to the document write after the run has finished.
		eventBus.emit(event);
		await settle();
		const afterWorker = await db
			.select()
			.from(tasks)
			.where(eq(tasks.workflowId, wf?.id ?? ""));
		await write();
		await settle();
		const afterPerson = await db
			.select()
			.from(tasks)
			.where(eq(tasks.workflowId, wf?.id ?? ""));
		expect([afterWorker.length, afterPerson.map((x) => x.workflowStepId).sort()]).toEqual([
			1,
			["tidy", "work"],
		]);
	});
});

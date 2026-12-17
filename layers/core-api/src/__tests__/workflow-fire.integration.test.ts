/**
 * An event workflow, end to end through the real app: `edit_workflow` saves it, a real
 * `edit_task` change fires it, and the firing creates a real task for the step's agent —
 * only for its own team, only on the state it filters for, and never on its own task.
 */

import { type HyperIdleDb, tasks, teams, users, userTeams } from "@hyperidle/db";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { eq } from "drizzle-orm";
import type { Hono } from "hono";
import { describe, expect, test } from "../__testing__/test-fixtures.js";

const NOW = new Date(Date.now() - 60_000).toISOString();
const FOUNDER = "u-wf-founder";
const AGENT = "u-wf-retro";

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
					event: "task.changed",
					filter: { state: "done" },
					prompt: "Write down what we learned.",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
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
	});

	test("a paused workflow does not fire", async ({ db, app, asPerson }) => {
		await seed(db);
		await asPerson(FOUNDER);
		await act(app, "edit_workflow", {
			add: [
				{
					teamId: "t-wf-a",
					name: "Write the retro",
					event: "task.changed",
					filter: { state: "done" },
					paused: true,
					steps: [{ who: { type: "agent", agentId: AGENT } }],
				},
			],
		});
		const inA = await makeTask(app, "t-wf-a", "Ship the thing");
		await act(app, "edit_task", { id: inA, state: "done" });
		await settle();
		expect(await workflowTasks(db)).toHaveLength(0);
	});

	test("a workflow switched to by hand loses its trigger and no longer fires", async ({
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
					event: "task.changed",
					filter: { state: "done" },
					steps: [{ who: { type: "agent", agentId: AGENT } }],
				},
			],
		})) as unknown as { id: string }[];
		const [byHand] = (await act(app, "edit_workflow", {
			change: [{ id: made?.id, event: null, schedule: null }],
		})) as unknown as { event: string | null; filter: unknown; schedule: string | null }[];
		const inA = await makeTask(app, "t-wf-a", "Ship the thing");
		await act(app, "edit_task", { id: inA, state: "done" });
		await settle();
		expect([byHand?.event, byHand?.filter, byHand?.schedule]).toEqual([null, null, null]);
		expect(await workflowTasks(db)).toHaveLength(0);
	});

	test("clearing an event rejects a filter supplied without a trigger", async ({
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
					event: "task.changed",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
				},
			],
		})) as unknown as { id: string }[];
		await expect(
			act(app, "edit_workflow", {
				change: [{ id: made?.id, event: null, filter: { state: "done" } }],
			}),
		).rejects.toThrow("Only an event trigger can have a filter.");
	});

	test("search_workflows and a pause both name the workflow's prompt document", async ({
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
					event: "task.changed",
					prompt: "Write down what we learned.",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
				},
			],
		})) as unknown as { id: string; documentId: string }[];
		const found = (await act(app, "search_workflows", { agentId: AGENT })) as unknown as {
			documentId: string | null;
		}[];
		const [paused] = (await act(app, "edit_workflow", {
			change: [{ id: made?.id, paused: true }],
		})) as unknown as { documentId: string | null }[];
		expect(typeof made?.documentId).toBe("string");
		expect([found.map((w) => w.documentId), paused?.documentId]).toEqual([
			[made?.documentId],
			made?.documentId,
		]);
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
					event: "thread.created",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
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
					event: "thread.message",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
				},
			],
		});
		const inThread = async (teamId: string): Promise<string> => {
			const data = await act(app, "adjust_thread", { host: { kind: "team", id: teamId } });
			return (data.thread as { id: string }).id;
		};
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
					event: "user.changed",
					steps: [{ who: { type: "agent", agentId: AGENT } }],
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
});

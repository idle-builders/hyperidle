/**
 * A task in review waits on one card: only a verdict on that card moves it, any other verdict is a
 * reply, and a card turned back into a plain message sends the task back to work.
 */
import { type HyperIdleDb, inbox, tasks, teams, users, userTeams } from "@hyperidle/db";
import { and, eq } from "drizzle-orm";
import type { Hono } from "hono";
import { describe, expect, test } from "../__testing__/test-fixtures.js";

const NOW = new Date(Date.now() - 60_000).toISOString();
const PERSON = "u-card-person";
const AGENT = "u-card-agent";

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
	await db.insert(teams).values({ id: "t-card", name: "Card", createdAt: NOW });
	await db.insert(users).values([
		{ id: PERSON, kind: "human", name: "Pat", role: "member", status: "active", createdAt: NOW },
		{ id: AGENT, kind: "ai", name: "Bot", role: "member", status: "active", createdAt: NOW },
	]);
	await db.insert(userTeams).values([
		{ userId: PERSON, teamId: "t-card" },
		{ userId: AGENT, teamId: "t-card" },
	]);
}

type As = (id: string) => Promise<void>;

async function card(
	app: Hono,
	asPerson: As,
	task: { id: string; threadId: string },
): Promise<string> {
	await asPerson(AGENT);
	const sent = await act(app, "send_message", {
		threadId: task.threadId,
		review: { title: "Look", reasoning: ["done"], taskId: task.id },
	});
	return (sent.message as { id: string }).id;
}

async function verdict(
	app: Hono,
	asPerson: As,
	threadId: string,
	id: string,
	decision: string,
): Promise<void> {
	await asPerson(PERSON);
	await act(app, "send_message", {
		threadId,
		verdict: { decision, resolvesMessageId: id, note: "Try again." },
	});
}

async function state(db: HyperIdleDb, id: string): Promise<string | undefined> {
	return (await db.select().from(tasks).where(eq(tasks.id, id)))[0]?.state;
}

describe("a task in review waits on one card", () => {
	test("a verdict on an older card is a reply; one on the waited-on card moves the task", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const made = await act(app, "edit_task", {
			teamId: "t-card",
			title: "Write",
			ownerAgentId: AGENT,
		});
		const task = made.task as { id: string; threadId: string };
		const older = await card(app, asPerson, task);
		const current = await card(app, asPerson, task);
		await verdict(app, asPerson, task.threadId, older, "approve");
		const afterOlder = await state(db, task.id);
		await verdict(app, asPerson, task.threadId, current, "reject");
		expect([afterOlder, await state(db, task.id)]).toEqual(["review", "in_progress"]);
		const answers = await db
			.select({ cardId: inbox.objectId })
			.from(inbox)
			.where(and(eq(inbox.userId, AGENT), eq(inbox.reason, "review_answered")));
		expect(answers).toEqual([{ cardId: current }]);
	});

	test("a card turned back into a plain message sends its task back to work", async ({
		db,
		app,
		asPerson,
	}) => {
		await seed(db);
		await asPerson(PERSON);
		const made = await act(app, "edit_task", {
			teamId: "t-card",
			title: "Write",
			ownerAgentId: AGENT,
		});
		const task = made.task as { id: string; threadId: string };
		const id = await card(app, asPerson, task);
		await asPerson(AGENT);
		await act(app, "send_message", { threadId: task.threadId, messageId: id, text: "never mind" });
		expect(await state(db, task.id)).toBe("in_progress");
	});
});

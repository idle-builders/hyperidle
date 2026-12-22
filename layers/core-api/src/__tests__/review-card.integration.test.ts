/**
 * A task in review waits on one card: only a verdict on that card moves it, any other verdict is a
 * reply, and a card turned back into a plain message sends the task back to work.
 */
import { type HyperIdleDb, inbox, messages, tasks, teams, users, userTeams } from "@hyperidle/db";
import { and, eq, sql } from "drizzle-orm";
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

test("a failed task transition or commit leaves the review open and retryable", async ({
	db,
	app,
	asPerson,
	eventBus,
}) => {
	await seed(db);
	await asPerson(PERSON);
	const task = (
		await act(app, "edit_task", { teamId: "t-card", title: "Trial", ownerAgentId: AGENT })
	).task as { id: string; threadId: string };
	const id = await card(app, asPerson, task);
	await asPerson(PERSON);
	const body = {
		threadId: task.threadId,
		clientKey: "review:trial:01",
		verdict: { decision: "reject", resolvesMessageId: id, note: "Name the date" },
	};
	const send = () =>
		app.request("/api/actions/send_message", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
	const wakes = () => db.select().from(inbox).where(eq(inbox.objectId, id));
	const before = await wakes();
	const emitted: unknown[] = [];
	const off = eventBus.on("*", (e) => emitted.push(e));
	await db.execute(
		sql`CREATE FUNCTION fail_review() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'review fault'; END $$`,
	);
	try {
		for (const trigger of [
			sql`CREATE TRIGGER fault BEFORE UPDATE ON tasks FOR EACH ROW EXECUTE FUNCTION fail_review()`,
			sql`CREATE CONSTRAINT TRIGGER fault AFTER UPDATE ON tasks DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_review()`,
		]) {
			await db.execute(trigger);
			try {
				expect((await send()).ok).toBe(false);
				expect(
					await db
						.select({ type: messages.type, resolved: messages.resolvedAt })
						.from(messages)
						.where(eq(messages.threadId, task.threadId)),
				).toEqual([{ type: "review", resolved: null }]);
				expect(await state(db, task.id)).toBe("review");
				expect(await wakes()).toEqual(before);
				expect(emitted).toEqual([]);
			} finally {
				await db.execute(sql`DROP TRIGGER fault ON tasks`);
			}
		}
		const result = await act(app, "send_message", body);
		expect(result.verdictEffect).toBe("current");
		expect(await act(app, "send_message", body)).toMatchObject({
			message: result.message,
			verdictEffect: "current",
		});
		expect(await state(db, task.id)).toBe("in_progress");
		expect(await wakes()).toHaveLength(before.length + 1);
	} finally {
		off();
		await db.execute(sql`DROP FUNCTION fail_review()`);
	}
});

test("two people deciding one card create one verdict and one wake", async ({
	db,
	app,
	pluginsApp,
	asPerson,
}) => {
	await seed(db);
	const other = "other-person";
	await db.insert(users).values({
		id: other,
		kind: "human",
		name: "Sam",
		role: "member",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId: other, teamId: "t-card" });
	await asPerson(PERSON);
	const task = (
		await act(app, "edit_task", { teamId: "t-card", title: "Trial", ownerAgentId: AGENT })
	).task as { id: string; threadId: string };
	const id = await card(app, asPerson, task);
	await asPerson(PERSON);
	await asPerson(other, pluginsApp);
	const decide = async (client: Hono, decision: string) =>
		(
			await client.request("/api/actions/send_message", {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					threadId: task.threadId,
					clientKey: `review:race:${decision}`,
					verdict: { decision, resolvesMessageId: id, note: "Check billing" },
				}),
			})
		).json();
	const replies = await Promise.all([decide(app, "approve"), decide(pluginsApp, "reject")]);
	expect(replies).toEqual(
		expect.arrayContaining([
			expect.objectContaining({
				ok: true,
				data: expect.objectContaining({ verdictEffect: "current" }),
			}),
			expect.objectContaining({
				ok: false,
				problems: [expect.objectContaining({ code: "verdict_race" })],
			}),
		]),
	);
	expect(
		await db
			.select()
			.from(messages)
			.where(and(eq(messages.threadId, task.threadId), eq(messages.type, "verdict"))),
	).toHaveLength(1);
	expect(
		await db
			.select()
			.from(inbox)
			.where(and(eq(inbox.objectId, id), eq(inbox.reason, "review_answered"))),
	).toHaveLength(1);
});

test("assigning a run alongside a verdict cannot restore the settled round", async ({
	app,
	db,
	asPerson,
}) => {
	await seed(db);
	await asPerson(PERSON);
	const task = (
		await act(app, "edit_task", { teamId: "t-card", title: "Trial", ownerAgentId: AGENT })
	).task as { id: string; threadId: string };
	const id = await card(app, asPerson, task);
	await asPerson(PERSON);
	const send = async (name: string, body: unknown) =>
		(
			await app.request(`/api/actions/${name}`, {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify(body),
			})
		).json();
	const [reply, assignment] = await Promise.all([
		send("send_message", {
			threadId: task.threadId,
			verdict: { decision: "reject", resolvesMessageId: id, note: "Name billing day" },
		}),
		send("edit_task", { id: task.id, startRun: true, program: "codex" }),
	]);
	expect(reply).toMatchObject({ ok: true, data: { verdictEffect: "current" } });
	if (!assignment.ok) expect(assignment.problems[0].code).toBe("stale");
	expect((await act(app, "open_task", { id: task.id })).task).toMatchObject({
		state: "in_progress",
		reviewMessageId: null,
	});
}, 10000);

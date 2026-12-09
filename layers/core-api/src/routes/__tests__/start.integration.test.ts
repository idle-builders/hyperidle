/**
 * First start makes the person, their company (global team), and the first
 * conversation — once. No named agent is created; the person uses @claude
 * in the conversation, which starts a run.
 */
import { messages, subscriptions, teams, threads, users, userTeams } from "@hyperidle/db";
import { eq } from "drizzle-orm";
import { describe, expect } from "vitest";
import { test } from "../../__testing__/test-fixtures.js";

describe("first start", () => {
	test("makes the person and the first conversation, no named agent, no hello", async ({
		db,
		app,
		asPerson,
	}) => {
		// No user yet — the first request goes as nobody; auth falls back to u-founder.
		const start = () =>
			app.request("/api/start", {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ name: "Ada", company: "Product" }),
			});

		const res = await start();
		expect(res.status).toBe(200);

		const everyone = await db.select().from(users);
		const people = everyone.filter((u) => u.kind === "human");
		const namedAgents = everyone.filter((u) => u.kind === "ai" && u.role !== "system" && !u.run);
		expect(people.map((p) => p.name)).toEqual(["Ada"]);
		// No named agents on a fresh install — the person starts conversations with @claude.
		expect(namedAgents).toHaveLength(0);

		const { threadId } = (await res.json()) as { threadId: string };
		const [thread] = await db.select().from(threads);
		expect(thread?.id).toBe(threadId);
		expect(thread?.title).toBe("Getting started");
		// No hello message — the thread is empty until the person writes.
		const said = await db.select().from(messages);
		expect(said).toHaveLength(0);

		// The company "Product" is the first (and global) team; Ada is its default runner.
		const allTeams = await db.select().from(teams);
		expect(allTeams).toHaveLength(1);
		expect(allTeams[0]?.isGlobal).toBe(true);
		const adaMembership = await db
			.select()
			.from(userTeams)
			.where(eq(userTeams.userId, people[0]!.id));
		expect(adaMembership[0]?.isDefaultRunner).toBe(true);

		// Second call returns 409 — already started.
		await asPerson(people[0]!.id);
		expect((await start()).status).toBe(409);
	});

	test("@claude in the first conversation creates a run row that joins the thread", async ({
		db,
		app,
		asPerson,
	}) => {
		const startRes = await app.request("/api/start", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ name: "Ada", company: "Product" }),
		});
		expect(startRes.status).toBe(200);
		const { threadId } = (await startRes.json()) as { threadId: string };

		const everyone = await db.select().from(users);
		const person = everyone.find((u) => u.kind === "human");
		if (!person) throw new Error("person not created");
		await asPerson(person.id);

		// Person sends @claude in the first conversation.
		const sendRes = await app.request("/api/actions/send_message", {
			method: "POST",
			headers: { "Content-Type": "application/json", "X-API-Key": "hyperidle-dev-local" },
			body: JSON.stringify({ threadId, text: "@claude hi" }),
		});
		expect(sendRes.status).toBe(200);

		// A run row was created: kind=ai, run=true, program=claude.
		const after = await db.select().from(users);
		const runs = after.filter((u) => u.run === true);
		expect(runs).toHaveLength(1);
		expect(runs[0]?.program).toBe("claude");

		// The run joined the thread — no subscriptions needed.
		const [thread] = await db.select().from(threads).where(eq(threads.id, threadId));
		expect(JSON.parse(thread?.participants ?? "[]")).toEqual([person.id, runs[0]?.id]);
		const noSubscriptions = await db.select().from(subscriptions);
		expect(noSubscriptions.filter((r) => r.userId === runs[0]?.id)).toHaveLength(0);
	});
});

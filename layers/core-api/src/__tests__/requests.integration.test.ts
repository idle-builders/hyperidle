import { writeFile } from "node:fs/promises";
import { documents, messages, tasks, teams, threads, users } from "@hyperidle/db";
import { eq } from "drizzle-orm";
import { expect } from "vitest";
import { test } from "../__testing__/test-fixtures.js";

const createdAt = "2026-01-01T00:00:00.000Z";
const path = "/api/reads/list_requests";

function json(body: object): RequestInit {
	return {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	};
}

test("list_requests checks auth, visibility and eligibility before paging individual asks", async ({
	app,
	asPerson,
	db,
	requestWithoutAuth,
}) => {
	expect((await requestWithoutAuth(path, json({}))).status).toBe(401);
	expect((await app.request(path, json({}))).status).toBe(403);
	await db.insert(users).values([
		...["reader", "sender", "other"].map((id) => ({
			id,
			name: id,
			kind: "human",
			role: "founder",
			status: "active",
			createdAt,
		})),
		{ id: "bot", name: "Bot", kind: "ai", role: "agent", status: "active", createdAt },
	]);
	await asPerson("reader");
	for (const input of [
		{ limit: 0 },
		{ limit: 51 },
		{ limit: 1.5 },
		{ before: { createdAt } },
		{ before: { createdAt: "yesterday", messageId: "q1" } },
		{ before: { createdAt, messageId: "" } },
		{ extra: true },
	]) {
		expect((await app.request(path, json(input))).status).toBe(400);
	}

	await db.insert(teams).values({ id: "team-1", name: "Core", createdAt });
	await db.insert(documents).values({
		id: "doc",
		title: "Host",
		body: "",
		scopeKind: "factory",
		scopeId: null,
		format: "markdown",
		status: "active",
		updatedBy: "sender",
		createdAt,
		updatedAt: createdAt,
	});
	const shared = {
		initiatorId: "sender",
		participants: JSON.stringify(["reader", "sender", "other", "bot"]),
		lastActiveAt: createdAt,
		createdAt,
	};
	await db.insert(threads).values([
		{ ...shared, id: "dm", hostKind: "user", hostId: "sender" },
		{ ...shared, id: "hidden", hostKind: "user", hostId: "sender", participants: '["sender"]' },
		{ ...shared, id: "deleted", hostKind: "user", hostId: "sender", deletedAt: createdAt },
		{ ...shared, id: "linked", hostKind: "document", hostId: "doc" },
		{ ...shared, id: "team-t", hostKind: "team", hostId: "team-1", participants: '["sender"]' },
	]);
	await db.insert(tasks).values({
		id: "inferred-never",
		teamId: "team-1",
		title: "Never infer",
		state: "in_progress",
		threadId: "team-t",
		createdAt,
		updatedAt: createdAt,
	});
	const question = { title: "Reminder", question: "When?", options: ["Day 7"] };
	const review = { title: "Trial email", reasoning: [] };
	const ask = {
		senderId: "sender",
		threadId: "dm",
		type: "questionnaire",
		payload: JSON.stringify(question),
		createdAt,
	};
	const round = { ...ask, type: "review", payload: JSON.stringify(review) };
	await db.insert(messages).values(
		[
			{ ...ask, id: "q1" },
			{ ...ask, id: "q2", createdAt: "2026-01-01T00:00:00.000001Z" },
			{ ...ask, id: "z-doc", threadId: "linked" },
			{ ...ask, id: "z-hidden", threadId: "hidden" },
			{ ...ask, id: "z-deleted-thread", threadId: "deleted" },
			{ ...ask, id: "z-deleted", deletedAt: createdAt },
			{ ...ask, id: "z-resolved", resolvedAt: createdAt },
			{ ...ask, id: "z-redacted", redactedAt: createdAt },
			{
				...ask,
				id: "z-redacted-payload",
				payload: JSON.stringify({ ...question, redacted: true }),
			},
			{ ...ask, id: "z-self", senderId: "reader" },
			{ ...round, id: "z-withdrawn", type: "plain" },
			{ ...round, id: "z-other", payload: JSON.stringify({ ...review, reviewer: "other" }) },
			{ ...round, id: "r1" },
			{
				...round,
				id: "r2",
				payload: JSON.stringify({ ...review, reviewer: "reader", taskId: "trial" }),
			},
			{ ...round, id: "r-team", threadId: "team-t", createdAt: "2026-01-01T01:00:00+01:00" },
			{ ...round, id: "z-superseded" },
			{
				...round,
				id: "z-successor",
				resolvedAt: createdAt,
				payload: JSON.stringify({ ...review, previousReviewId: "z-superseded" }),
			},
		].map((row) => ({ ...row, clientKey: row.id })),
	);
	const read = async (input = {}) => {
		const response = await app.request(path, json(input));
		expect(response.status).toBe(200);
		return response.json();
	};
	const ids = (page: { data: { items: { messageId: string }[] } }) =>
		page.data.items.map((item) => item.messageId);
	expect(ids(await read())).toEqual(["q2", "z-doc", "r2", "r1", "r-team", "q1"]);

	await db
		.update(documents)
		.set({ scopeKind: "user", scopeId: "sender" })
		.where(eq(documents.id, "doc"));
	const first = await read({ limit: 2 });
	expect(ids(first)).toEqual(["q2", "r2"]);
	expect(first.data.items[0].createdAt).toMatch(/\.000001Z$/);
	expect(first.data.next).toEqual({ createdAt, messageId: "r2" });
	const second = await read({ limit: 2, before: first.data.next });
	expect(ids(second)).toEqual(["r1", "r-team"]);
	expect(second.data.next).toEqual({
		createdAt: "2026-01-01T01:00:00+01:00",
		messageId: "r-team",
	});
	const tail = await read({ limit: 1, before: second.data.next });
	expect(ids(tail)).toEqual(["q1"]);
	expect(tail.data.next).toBeNull();
	expect(await read({ before: { createdAt, messageId: "q1" } })).toEqual({
		ok: true,
		data: { items: [], next: null },
	});
	const precise = await read({ limit: 1 });
	expect(ids(await read({ before: precise.data.next }))).toEqual(["r2", "r1", "r-team", "q1"]);
	const sample = await read();
	expect(sample.data.next).toBeNull();
	expect(sample.data.items[2]).toEqual({
		threadId: "dm",
		messageId: "r1",
		senderId: "sender",
		kind: "review",
		title: review.title,
		createdAt,
		taskId: null,
	});
	expect(sample.data.items[1].taskId).toBe("trial");
	expect(sample.data.items[3]).toMatchObject({ messageId: "r-team", taskId: null });

	await asPerson("bot");
	expect(ids(await read())).toEqual(["q2", "z-self", "q1"]);

	await asPerson("other");
	expect(ids(await read())).toEqual(["q2", "z-self", "z-other", "r1", "r-team", "q1"]);
	await db.update(messages).set({ resolvedAt: createdAt }).where(eq(messages.id, "q2"));
	expect(ids(await read())).toEqual(["z-self", "z-other", "r1", "r-team", "q1"]);
	await db.insert(messages).values(
		Array.from({ length: 50 }, (_, i) => ({
			...ask,
			id: `extra-${i}`,
			clientKey: `extra-${i}`,
		})),
	);
	const defaultPage = await read();
	expect(ids(defaultPage)).toHaveLength(20);
	expect(defaultPage.data.next).toEqual({
		createdAt: defaultPage.data.items[19].createdAt,
		messageId: defaultPage.data.items[19].messageId,
	});
	const maxPage = await read({ limit: 50 });
	expect(ids(maxPage)).toHaveLength(50);
	expect(maxPage.data.next).not.toBeNull();
	const overflow = await read({ limit: 50, before: maxPage.data.next });
	expect(ids(overflow)).toHaveLength(5);
	expect(overflow.data.next).toBeNull();
	if (process.env.HYPERIDLE_REQUESTS_EXAMPLE) {
		await writeFile(process.env.HYPERIDLE_REQUESTS_EXAMPLE, `${JSON.stringify(sample, null, 2)}\n`);
	}
});

test("list_requests matches currentAsks supersession and fills limit across filtered batches", async ({
	app,
	asPerson,
	db,
}) => {
	await db.insert(users).values(
		["reader", "a1", "a2"].map((id) => ({
			id,
			name: id,
			kind: id === "reader" ? "human" : "ai",
			role: "member",
			status: "active",
			createdAt,
		})),
	);
	await asPerson("reader");
	await db.insert(documents).values({
		id: "private-doc",
		title: "Private",
		body: "",
		scopeKind: "user",
		scopeId: "a1",
		format: "markdown",
		status: "active",
		updatedBy: "a1",
		createdAt,
		updatedAt: createdAt,
	});
	const shared = {
		initiatorId: "a1",
		participants: JSON.stringify(["reader", "a1", "a2"]),
		lastActiveAt: createdAt,
		createdAt,
	};
	await db.insert(threads).values([
		{ ...shared, id: "t-sup", hostKind: "user", hostId: "a1" },
		{ ...shared, id: "t-revoked", hostKind: "document", hostId: "private-doc" },
	]);
	const rev = (extra: Record<string, unknown> = {}) =>
		JSON.stringify({ title: "Review", reasoning: [], ...extra });
	const qst = JSON.stringify({ title: "Question", question: "Pick?", options: ["A"] });
	const t1 = "2026-01-01T00:00:01.000Z";
	const tDone = "2026-01-01T00:00:02.000Z";
	const r = (
		id: string,
		extra: Record<string, unknown> = {},
		row: Record<string, unknown> = {},
	) => ({
		threadId: "t-sup",
		senderId: "a1",
		type: "review",
		createdAt,
		payload: rev(extra),
		...row,
		id,
	});

	await db.insert(messages).values(
		[
			// 60 newer asks on a revoked document thread force multi-batch keyset paging
			...Array.from({ length: 60 }, (_, i) =>
				r(
					`revoked-${String(i).padStart(2, "0")}`,
					{},
					{
						threadId: "t-revoked",
						type: "questionnaire",
						payload: qst,
						createdAt: `2026-01-02T00:00:${String(i).padStart(2, "0")}.000Z`,
					},
				),
			),
			// Unresolved previousReviewId successor hides predecessor; successor stays visible
			r("r-prev-old", { taskId: "k-prev" }),
			r("r-prev-new", { taskId: "k-prev", previousReviewId: "r-prev-old" }, { createdAt: t1 }),
			// Later verdict (1µs later, same sender+thread+task) supersedes for both taskId and null taskId
			r("r-verdict-old", { taskId: "k-verdict" }),
			r(
				"r-verdict-later",
				{ taskId: "k-verdict" },
				{ createdAt: "2026-01-01T00:00:00.000001Z", resolvedAt: tDone },
			),
			r("r-null-old"),
			r("r-null-later", {}, { createdAt: "2026-01-01T00:00:00.000001Z", resolvedAt: tDone }),
			// Same-instant resolved review in different ISO format must NOT supersede
			r("r-same-instant", { taskId: "k-tie" }),
			r(
				"r-same-instant-done",
				{ taskId: "k-tie" },
				{ createdAt: "2026-01-01T00:00:00Z", resolvedAt: tDone },
			),
			// Co-threaded different task and different sender stay independent
			r("r-other-task", { taskId: "k-independent" }),
			r("r-other-sender", { taskId: "k-verdict" }, { senderId: "a2" }),
			// Later unresolved unlinked review and deleted/withdrawn successors do not supersede
			r("r-open-1", { taskId: "k-open" }),
			r("r-open-2", { taskId: "k-open" }, { createdAt: t1 }),
			r("r-del-succ-target", { taskId: "k-del" }),
			r(
				"r-del-succ",
				{ taskId: "k-del", previousReviewId: "r-del-succ-target" },
				{ createdAt: t1, deletedAt: tDone, resolvedAt: tDone },
			),
			r("r-wd-succ-target", { taskId: "k-wd" }),
			r(
				"r-wd-succ",
				{},
				{
					type: "plain",
					createdAt: t1,
					resolvedAt: tDone,
					payload: JSON.stringify({ text: "Withdrawn" }),
				},
			),
			// Independent questionnaires stay visible even when a later questionnaire is resolved
			r("q-ind-1", {}, { type: "questionnaire", payload: qst }),
			r(
				"q-ind-2",
				{},
				{ type: "questionnaire", createdAt: "2026-01-01T00:00:00.500Z", payload: qst },
			),
			r(
				"q-ind-done",
				{},
				{ type: "questionnaire", createdAt: t1, resolvedAt: tDone, payload: qst },
			),
		].map((row) => ({ ...row, clientKey: row.id })),
	);

	const read = async (input = {}) => {
		const response = await app.request(path, json(input));
		expect(response.status).toBe(200);
		return response.json();
	};
	const ids = (page: { data: { items: { messageId: string }[] } }) =>
		page.data.items.map((item) => item.messageId);

	const first = await read({ limit: 2 });
	expect(ids(first)).toEqual(["r-prev-new", "r-open-2"]);
	expect(first.data.next).toEqual({
		createdAt: "2026-01-01T00:00:01.000Z",
		messageId: "r-open-2",
	});
	const rest = await read({ limit: 20, before: first.data.next });
	expect(ids(rest)).toEqual([
		"q-ind-2",
		"r-wd-succ-target",
		"r-same-instant",
		"r-other-task",
		"r-other-sender",
		"r-open-1",
		"r-del-succ-target",
		"q-ind-1",
	]);
	expect(rest.data.next).toBeNull();
});

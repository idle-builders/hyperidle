import {
	agentSessions,
	documents,
	type HyperIdleDb,
	messages,
	threads,
	users,
} from "@hyperidle/db";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { eq } from "drizzle-orm";
import { expect } from "vitest";
import { createServiceTestApp, test } from "../__testing__/test-fixtures.js";
import { buildCoreActions } from "../actions/compose.js";
import { disposeApp } from "../app.js";

const reader = "mixed-search-reader";
const owner = "mixed-search-owner";
const older = "2025-01-01T00:00:00.000Z";
const newer = "2025-01-02T00:00:00.000Z";
const query = "zebra_100%";

async function seedSearch(db: HyperIdleDb) {
	await db.insert(users).values(
		[reader, owner].map((id) => ({
			id,
			kind: "human" as const,
			name: id,
			role: "founder" as const,
			status: "active" as const,
			createdAt: older,
		})),
	);
	await db.insert(documents).values(
		["revoked-doc", "readable-doc"].map((id) => ({
			id,
			title: id,
			body: "",
			format: "markdown" as const,
			status: "active" as const,
			scopeKind: "user" as const,
			scopeId: reader,
			updatedBy: reader,
			version: 1,
			createdAt: older,
			updatedAt: older,
		})),
	);

	const revokedIds = Array.from({ length: 55 }, (_, index) => `revoked-${index}`);
	const readableIds = ["readable-a", "readable-b", "readable-hidden"];
	const participants = JSON.stringify([reader, SYSTEM_ACTOR_ID]);
	await db.insert(threads).values(
		[...revokedIds, ...readableIds].map((id) => {
			const revoked = id.startsWith("revoked-");
			return {
				id,
				hostKind: "document",
				hostId: revoked ? "revoked-doc" : "readable-doc",
				initiatorId: reader,
				participants,
				lastActiveAt: revoked ? newer : older,
				createdAt: older,
			};
		}),
	);

	await db.insert(messages).values(
		[...revokedIds, ...readableIds].flatMap((threadId) => {
			const hidden = threadId === "readable-hidden";
			const appTitle = hidden ? "zebraX100" : query;
			return [
				{ text: hidden ? query : `First message for ${threadId}`, redacted: hidden },
				{
					text: `<!doctype html><html><head><title>${appTitle}</title></head><body><p title="${query}">App body</p></body></html>`,
					format: "html",
				},
				{ text: hidden ? "zebraX100" : `Plan for ${query}` },
			].map(({ text, format, redacted }, index) => ({
				id: `${threadId}-${index}`,
				senderId: reader,
				threadId,
				type: "plain" as const,
				payload: JSON.stringify({ text, format }),
				clientKey: `${threadId}-${index}`,
				createdAt: index > 0 && threadId.startsWith("revoked-") ? newer : older,
				redactedAt: redacted ? newer : null,
			}));
		}),
	);

	// The stale participant list still includes the reader after access is revoked.
	await db.update(documents).set({ scopeId: owner }).where(eq(documents.id, "revoked-doc"));
}

test("global search skips revoked conversations and apps before applying limits", async ({
	app,
	db,
	asPerson,
}) => {
	await seedSearch(db);
	await asPerson(reader);
	const response = await app.request(`/api/search?q=${encodeURIComponent(query)}`);
	expect(response.status).toBe(200);
	const body = (await response.json()) as {
		conversations: { id: string; title: string }[];
		apps: { id: string; title: string; on: { kind: string; id: string } }[];
	};
	expect(body.conversations.map(({ id, title }) => ({ id, title }))).toEqual([
		{ id: "readable-a", title: "First message for readable-a" },
		{ id: "readable-b", title: "First message for readable-b" },
	]);
	expect(body.apps.map(({ id, title, on }) => ({ id, title, on }))).toEqual([
		{ id: "readable-a-1", title: query, on: { kind: "thread", id: "readable-a" } },
		{ id: "readable-b-1", title: query, on: { kind: "thread", id: "readable-b" } },
	]);
});

test("thread text search fills the limit with readable hits in descending tie order", async ({
	db,
	eventBus,
}) => {
	await seedSearch(db);
	const action = buildCoreActions({}).find((entry) => entry.declaration.name === "search_threads");
	if (!action) throw new Error("search_threads action is missing");
	const input = { text: `Plan for ${query}`, limit: 2 };
	const result = await action.run({ actor: reader, db, eventBus, now: newer }, input);
	expect(result.ok && (result.data as { id: string }[]).map(({ id }) => id)).toEqual([
		"readable-b",
		"readable-a",
	]);
	// A private document would hide a missing system-actor check.
	await db
		.update(documents)
		.set({ scopeKind: "factory", scopeId: null })
		.where(eq(documents.id, "readable-doc"));
	const systemResult = await action.run(
		{ actor: SYSTEM_ACTOR_ID, db, eventBus, now: newer },
		input,
	);
	expect(systemResult.ok && systemResult.data).toEqual([]);
});

test("thread search matches live text or decoded app metadata and keeps host titles visible", async ({
	db,
	eventBus,
}) => {
	await seedSearch(db);
	const base = {
		hostKind: "factory",
		hostId: "",
		initiatorId: owner,
		participants: JSON.stringify([reader]),
		lastActiveAt: older,
		createdAt: older,
	};
	const cases = [
		{ id: "wrong-array", participants: JSON.stringify([reader, 42]) },
		{ id: "greek", payload: JSON.stringify({ text: "<title>ΟΣ</title>", format: "html" }) },
		{ id: "key", payload: JSON.stringify({ [query]: "other" }) },
		{ id: "metadata", payload: JSON.stringify({ text: "other", label: query }) },
		{ id: "nonstring", payload: JSON.stringify({ text: [query] }) },
		{ id: "broken-payload", payload: `{"text":"${query}` },
		{ id: "broken-participants", participants: `["${reader}"` },
		{ id: "object-participants", participants: JSON.stringify({ actor: reader }) },
		{ id: "redacted", payload: JSON.stringify({ text: query, redacted: true }) },
		{ id: "deleted" },
		{ id: "wildcard", payload: JSON.stringify({ text: "zebraX100X" }) },
		{ id: "answer" },
		{ id: "factory-title", title: query, participants: "[]" },
		{ id: "team-title", title: query, hostKind: "team", participants: "[]" },
		{
			id: "document-title",
			title: query,
			hostKind: "document",
			hostId: "readable-doc",
			participants: "[]",
		},
		{
			id: "app-title",
			payload: JSON.stringify({
				text: `<title>&lt;&amp;&gt; ${query.toUpperCase()}</title>`,
				format: "html",
			}),
		},
		{
			id: "app-summary",
			payload: JSON.stringify({
				text: '<meta name="description" content="&lt;&amp;&gt;"><title>Other</title>',
				format: "html",
			}),
		},
		{
			id: "decoys",
			lastActiveAt: newer,
			payload: JSON.stringify({ text: `<title>${query}</title>`, format: "html" }),
		},
	];
	await db.insert(threads).values(cases.map(({ payload: _, ...row }) => ({ ...base, ...row })));
	await db.insert(messages).values(
		cases.flatMap(({ id, payload }) => {
			const message = {
				id: `${id}-message`,
				threadId: id,
				senderId: owner,
				clientKey: `${id}-message`,
				type: id === "answer" ? ("answer" as const) : ("plain" as const),
				payload: payload ?? JSON.stringify({ text: query }),
				createdAt: older,
				deletedAt: id === "deleted" ? newer : null,
			};
			return id === "decoys"
				? [
						...Array.from({ length: 110 }, (_, index) => ({
							...message,
							id: `decoy-${index}`,
							clientKey: `decoy-${index}`,
							payload: JSON.stringify({
								text: `<p title="${query} <&>">Other</p>`,
								format: "html",
							}),
						})),
						message,
					]
				: [message];
		}),
	);
	const action = buildCoreActions({}).find((entry) => entry.declaration.name === "search_threads");
	if (!action) throw new Error("search_threads action is missing");
	const ctx = { actor: reader, db, eventBus, now: newer };
	const greek = await action.run(ctx, { text: "ος" });
	expect.soft(greek).toMatchObject({ ok: true, data: [{ id: "greek" }] });
	const literal = await action.run(ctx, { text: query, limit: 8 });
	expect(literal.ok && (literal.data as { id: string }[]).map(({ id }) => id)).toEqual([
		"decoys",
		"team-title",
		"readable-b",
		"readable-a",
		"factory-title",
		"document-title",
		"app-title",
		"answer",
	]);
	const punctuation = await action.run(ctx, { text: "<&>", limit: 2 });
	expect(punctuation.ok && (punctuation.data as { id: string }[]).map(({ id }) => id)).toEqual([
		"app-title",
		"app-summary",
	]);
});

test("session notes follow direct conversation membership and system document restrictions", async ({
	db,
	eventBus,
}) => {
	await seedSearch(db);
	await db.insert(threads).values({
		id: "direct",
		hostKind: "user",
		hostId: owner,
		participants: JSON.stringify([owner]),
		initiatorId: owner,
		createdAt: older,
		lastActiveAt: older,
	});
	await db
		.update(documents)
		.set({ scopeKind: "factory", scopeId: null })
		.where(eq(documents.id, "readable-doc"));
	await db.insert(agentSessions).values(
		["direct", "readable-a"].map((threadId) => ({
			id: threadId,
			threadId,
			agentId: owner,
			state: "ended",
			handoverNotes: "Notes",
			endedAt: newer,
		})),
	);
	const action = buildCoreActions({}).find((a) => a.declaration.name === "search_sessions")!;
	const run = async (actor: string, threadId?: string) =>
		action.run({ db, eventBus, actor, now: newer }, { threadId, withHandoverNotes: true });
	expect.soft(await run(reader)).toMatchObject({ ok: true, data: [{ id: "readable-a" }] });
	expect.soft(await run(reader, "direct")).toMatchObject({ ok: true, data: [] });
	expect.soft(await run(SYSTEM_ACTOR_ID)).toMatchObject({ ok: true, data: [] });
	expect(await run(owner, "direct")).toMatchObject({ ok: true, data: [{ id: "direct" }] });
});

test("both search endpoints point to the visible structured message", async ({
	app,
	db,
	eventBus,
	asPerson,
}) => {
	await seedSearch(db);
	await asPerson(reader);
	await db.update(threads).set({ title: "Planning title" }).where(eq(threads.id, "readable-a"));
	const cases = [
		{
			type: "questionnaire",
			payload: {
				title: "A question",
				question: "When should we ship?",
				options: ["Day 7", "hidden unselected"],
			},
			query: "should we ship",
		},
		{
			type: "answer",
			payload: { option: "Day 7", resolvesMessageId: "hidden reference" },
			query: "Day 7",
		},
		{ type: "answer", payload: { text: "After lunch" }, query: "after lunch" },
		{
			type: "review",
			payload: { title: "Release review", reasoning: ["hidden reason"] },
			query: "Release review",
		},
		{ type: "verdict", payload: { note: "Fix the header" }, query: "Fix the header" },
		{ type: "answer", payload: { option: "hidden payload", redacted: true }, query: null },
		{ type: "answer", payload: { option: "hidden column" }, query: null, redactedAt: newer },
		{ type: "answer", payload: { option: "hidden deletion" }, query: null, deletedAt: newer },
	] as const;
	await db.insert(messages).values(
		cases.map(({ type, payload, ...row }, index) => ({
			id: `structured-${index}`,
			clientKey: `structured-${index}`,
			threadId: "readable-a",
			senderId: reader,
			createdAt: newer,
			type,
			payload: JSON.stringify(payload),
			redactedAt: "redactedAt" in row ? row.redactedAt : null,
			deletedAt: "deletedAt" in row ? row.deletedAt : null,
		})),
	);
	async function search(text: string, server = app) {
		const find = await server.request(`/api/search?q=${encodeURIComponent(text)}`);
		const action = await server.request("/api/actions/search_threads", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ text }),
		});
		expect(find.status).toBe(200);
		expect(action.status).toBe(200);
		return [(await find.json()).conversations, (await action.json()).data];
	}
	for (const [index, row] of cases.entries()) {
		if (row.query === null) continue;
		const [find, action] = await search(row.query);
		const match = { id: "readable-a", matchedMessageId: `structured-${index}` };
		expect(find).toMatchObject([
			{ ...match, snippet: expect.stringMatching(new RegExp(row.query, "i")) },
		]);
		expect(action).toMatchObject([match]);
	}
	expect(await search("A question")).toMatchObject([
		[{ id: "readable-a", snippet: "A question", matchedMessageId: "structured-0" }],
		[{ id: "readable-a", matchedMessageId: "structured-0" }],
	]);
	expect(await search("hidden")).toEqual([[], []]);
	expect(await search("Planning title")).toMatchObject([
		[{ id: "readable-a", matchedMessageId: null }],
		[{ id: "readable-a", matchedMessageId: null }],
	]);
	const listing = await app.request("/api/actions/search_threads", {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({}),
	});
	expect(listing.status).toBe(200);
	expect(
		((await listing.json()).data as { matchedMessageId: string | null }[]).every(
			(row) => row.matchedMessageId === null,
		),
	).toBe(true);

	await disposeApp(app);
	const { app: restarted } = await createServiceTestApp(db, eventBus);
	try {
		await asPerson(reader, restarted);
		expect(await search("Day 7", restarted)).toMatchObject([
			[{ id: "readable-a", snippet: "Day 7", matchedMessageId: "structured-1" }],
			[{ id: "readable-a", matchedMessageId: "structured-1" }],
		]);
	} finally {
		await disposeApp(restarted);
	}
});

test("title fallback waits for real message matches across decoy pages and enforces literal titles", async ({
	app,
	db,
	asPerson,
}) => {
	await seedSearch(db);
	await asPerson(reader);
	const base = {
		hostKind: "document",
		hostId: "readable-doc",
		initiatorId: reader,
		participants: JSON.stringify([reader]),
		createdAt: older,
	};
	await db.insert(threads).values([
		{ ...base, id: "title-and-msg", title: "Day 7 plan", lastActiveAt: "2025-01-05T00:00:00.000Z" },
		{ ...base, id: "title-only", title: "Day 7 notes", lastActiveAt: "2025-01-04T00:00:00.000Z" },
		{ ...base, id: "non-literal", title: "**Day** 7", lastActiveAt: "2025-01-03T00:00:00.000Z" },
	]);
	const decoys = (threadId: string, count: number) =>
		Array.from({ length: count }, (_, i) => ({
			id: `${threadId}-decoy-${String(i).padStart(2, "0")}`,
			clientKey: `${threadId}-decoy-${i}`,
			threadId,
			senderId: reader,
			createdAt: older,
			type: "plain" as const,
			payload: JSON.stringify({ text: '<p title="Day 7">Other</p>', format: "html" }),
		}));
	await db.insert(messages).values([
		...decoys("title-and-msg", 55),
		{
			id: "title-and-msg-answer",
			clientKey: "title-and-msg-answer",
			threadId: "title-and-msg",
			senderId: reader,
			createdAt: newer,
			type: "answer",
			payload: JSON.stringify({ option: "Day 7" }),
		},
		...decoys("title-only", 55),
		...decoys("non-literal", 2),
	]);

	const findRes = await app.request(`/api/search?q=${encodeURIComponent("Day 7")}`);
	const actionRes = await app.request("/api/actions/search_threads", {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({ text: "Day 7" }),
	});
	expect(findRes.status).toBe(200);
	expect(actionRes.status).toBe(200);
	const findHits = (await findRes.json()).conversations;
	const actionHits = (await actionRes.json()).data;

	expect(findHits).toMatchObject([
		{ id: "title-and-msg", snippet: "Day 7", matchedMessageId: "title-and-msg-answer" },
		{ id: "title-only", snippet: "Day 7 notes", matchedMessageId: null },
	]);
	expect(findHits).toHaveLength(2);
	expect(actionHits).toMatchObject([
		{ id: "title-and-msg", matchedMessageId: "title-and-msg-answer" },
		{ id: "title-only", matchedMessageId: null },
	]);
	expect(actionHits).toHaveLength(2);
});

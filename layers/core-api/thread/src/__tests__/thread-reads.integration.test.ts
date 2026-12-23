import { messages, users } from "@hyperidle/db";
import { expect, test } from "@hyperidle/db/test-fixtures";
import { SYSTEM_ACTOR_ID, SYSTEM_ACTOR_NAME } from "@hyperidle/domain-model";
import { eq } from "drizzle-orm";
import * as reads from "../index.js";
import { readMessageWindow } from "../thread-service.js";
import { ctxFor, seedHuman, seedThreadRow, threadDeps } from "./_helpers.js";

test("reads bounded pages and exact detail from a live conversation", async ({ db }) => {
	const createdAt = "2026-01-01T00:00:00.123456Z";
	await seedHuman(db, "ada");
	await seedHuman(db, "ben");
	await seedThreadRow(db, "t", {
		hostKind: "direct",
		hostId: "ada",
		initiatorId: "ada",
		members: ["ada", "ben"],
	});
	const longText = `${"a".repeat(2047)}😀!`;
	const seed = (start: number, count: number) =>
		db.insert(messages).values(
			Array.from({ length: count }, (_, offset) => {
				const index = start + offset;
				const id = String(index).padStart(4, "0");
				return {
					id,
					threadId: "t",
					senderId: index % 2 ? "ben" : "ada",
					type: "plain",
					createdAt,
					clientKey: id,
					payload: JSON.stringify({ text: index === 2 ? longText : id }),
				};
			}),
		);
	await seed(0, 40);
	const deps = threadDeps();
	const ctx = ctxFor(db, "ada");
	const read = async (input: Omit<Parameters<typeof reads.readThreadWindow>[1], "id"> = {}) => {
		const result = await reads.readThreadWindow(ctx, { id: "t", ...input }, deps);
		if (!result.ok) throw new Error(JSON.stringify(result.problems));
		return result.data;
	};
	expect(await read()).toMatchObject({ older: null, newer: null, headMessageId: "0039" });
	await seed(40, 960);
	const latest = await read();
	expect(latest.rows).toHaveLength(40);
	expect(latest.older).toEqual({ id: "0960", createdAt });
	expect(latest.newer).toBeNull();
	const older = await read({ before: latest.older ?? undefined });
	expect(older.rows[0]?.id).toBe("0959");
	expect((await read({ after: older.newer ?? undefined })).rows).toEqual(latest.rows);
	const first = await read({ around: "0001" });
	expect(first.rows.map((row) => row.id)).toEqual(
		Array.from({ length: 40 }, (_, index) => String(39 - index).padStart(4, "0")),
	);
	expect(first.rows.find((row) => row.id === "0002")).toMatchObject({
		payload: { text: "a".repeat(2047) },
		truncated: true,
		clientKey: "0002",
		authorName: "ada",
	});
	expect(first.rows.find((row) => row.id === "0001")).not.toHaveProperty("clientKey");
	expect(await reads.readMessage(ctx, { threadId: "t", messageId: "0002" }, deps)).toMatchObject({
		ok: true,
		data: { message: { payload: { text: longText }, truncated: false } },
	});
	expect((await read({ around: "0998" })).rows).toEqual(latest.rows);
	await db.update(messages).set({ redactedAt: createdAt }).where(eq(messages.id, "0002"));
	await db.update(messages).set({ deletedAt: createdAt }).where(eq(messages.id, "0001"));
	await seed(1000, 40);
	await db
		.update(messages)
		.set({
			payload: JSON.stringify({ format: "html", text: "<script>private text</script>" }),
		})
		.where(eq(messages.id, "1039"));
	await db
		.update(messages)
		.set({
			type: "review",
			payload: JSON.stringify({ text: "Review content" }),
		})
		.where(eq(messages.id, "1038"));
	await db
		.update(messages)
		.set({
			type: "answer",
			payload: JSON.stringify({ option: "Day 7", resolvesMessageId: "internal-id" }),
		})
		.where(eq(messages.id, "1037"));
	await db
		.update(messages)
		.set({
			type: "questionnaire",
			payload: JSON.stringify({ title: "Reminder timing", question: "Which day?" }),
		})
		.where(eq(messages.id, "1036"));
	const refreshed = await read({ limit: 4 });
	expect(refreshed.rows.map((row) => row.payload)).toEqual([
		{ text: "HTML message" },
		{ text: "Structured message" },
		{ text: "Day 7" },
		{ text: "Reminder timing — Which day?" },
	]);
	expect((await read({ around: "0002" })).headMessageId).toBe("1039");
	expect((await read({ around: "0002" })).rows.find((row) => row.id === "0002")?.payload).toEqual({
		redacted: true,
	});
	expect(await reads.readMessage(ctx, { threadId: "t", messageId: "0002" }, deps)).toMatchObject({
		ok: true,
		data: { message: { payload: { redacted: true } } },
	});
	expect(await reads.readThreadWindow(ctx, { id: "t", around: "0001" }, deps)).toMatchObject({
		ok: false,
		problems: [{ code: "anchor_missing" }],
	});
	expect(
		await reads.readThreadWindow(ctxFor(db, "outside"), { id: "t", around: "0001" }, deps),
	).toMatchObject({
		ok: false,
		problems: [{ code: "not_found" }],
	});
	await seedThreadRow(db, "doc-thread", {
		hostKind: "document",
		hostId: "missing-doc",
		initiatorId: "ada",
		members: ["ada"],
	});
	expect(
		await reads.readMessage(ctx, { threadId: "doc-thread", messageId: "0002" }, deps),
	).toMatchObject({ ok: false, problems: [{ code: "not_found" }] });
	expect(
		await reads.readMessage(ctx, { threadId: "doc-thread", clientKey: "0002" }, deps),
	).toMatchObject({ ok: false, problems: [{ code: "not_found" }] });
	expect(
		await reads.readMessage(ctxFor(db, "outside"), { threadId: "t", clientKey: "0002" }, deps),
	).toMatchObject({ ok: false, problems: [{ code: "not_found" }] });

	// Direct clientKey reads isolate sender, honor deletion/redaction, and reject ambiguous selectors.
	expect(await reads.readMessage(ctx, { threadId: "t", clientKey: "0004" }, deps)).toMatchObject({
		ok: true,
		data: { message: { id: "0004", clientKey: "0004", payload: { text: "0004" } } },
	});
	// Other sender's live and deleted messages return null (never leak existence or content).
	expect(await reads.readMessage(ctx, { threadId: "t", clientKey: "0003" }, deps)).toEqual({
		ok: true,
		data: { message: null },
	});
	expect(await reads.readMessage(ctx, { threadId: "t", clientKey: "0001" }, deps)).toEqual({
		ok: true,
		data: { message: null },
	});
	// Caller's own deleted message returns not_found; caller's own redacted message returns redacted.
	await db.update(messages).set({ deletedAt: createdAt }).where(eq(messages.id, "0004"));
	expect(await reads.readMessage(ctx, { threadId: "t", clientKey: "0004" }, deps)).toMatchObject({
		ok: false,
		problems: [{ code: "not_found" }],
	});
	expect(await reads.readMessage(ctx, { threadId: "t", clientKey: "0002" }, deps)).toMatchObject({
		ok: true,
		data: { message: { id: "0002", clientKey: "0002", payload: { redacted: true } } },
	});
	// Explicit undefined messageId with clientKey does not drop into an unfiltered id lookup.
	expect(
		await reads.readMessage(
			ctx,
			{ threadId: "t", messageId: undefined, clientKey: "0006" } as unknown as Parameters<
				typeof reads.readMessage
			>[1],
			deps,
		),
	).toMatchObject({
		ok: true,
		data: { message: { id: "0006", clientKey: "0006" } },
	});
	for (const bad of [
		{ threadId: "t", messageId: "0006", clientKey: "0006" },
		{ threadId: "t" },
		{ threadId: "t", messageId: "" },
		{ threadId: "t", clientKey: "" },
		{ threadId: "", clientKey: "0006" },
	]) {
		expect(
			await reads.readMessage(ctx, bad as unknown as Parameters<typeof reads.readMessage>[1], deps),
		).toMatchObject({ ok: false, problems: [{ code: "invalid_input" }] });
	}
});

test("handles empty windows, payload redaction, malformed rows, author fallback, titles, and bounds", async ({
	db,
}) => {
	const createdAt = "2026-01-01T00:00:00.000Z";
	await seedHuman(db, "ada");
	await seedHuman(db, "ben");
	await db.insert(users).values([
		{
			id: SYSTEM_ACTOR_ID,
			kind: "ai",
			name: "",
			role: "system",
			status: "active",
			createdAt,
		},
		{
			id: "ast-ada",
			kind: "ai",
			name: "   ",
			role: "agent",
			status: "active",
			ownerUserId: "ada",
			createdAt,
		},
		{
			id: "nameless",
			kind: "human",
			name: "",
			role: "member",
			status: "active",
			createdAt,
		},
	]);
	await seedThreadRow(db, "dm", {
		hostKind: "user",
		hostId: "ada",
		initiatorId: "ada",
		members: ["ada", "ben"],
	});
	await seedThreadRow(db, "ast-dm", {
		hostKind: "agent",
		hostId: "ast-ada",
		initiatorId: "ada",
		members: ["ada", "ast-ada"],
	});
	const deps = threadDeps();
	const ctx = ctxFor(db, "ada");

	// Empty thread: null cursors and null head, DM title resolves other participant.
	expect(await reads.readThreadWindow(ctx, { id: "dm" }, deps)).toEqual({
		ok: true,
		data: {
			thread: { id: "dm", computedTitle: "ben" },
			rows: [],
			older: null,
			newer: null,
			headMessageId: null,
		},
	});
	expect(await reads.readThreadWindow(ctx, { id: "ast-dm" }, deps)).toMatchObject({
		ok: true,
		data: { thread: { id: "ast-dm", computedTitle: "Assistant" } },
	});

	// Direct boundary rejects incompatible selectors and out-of-range limits.
	expect(
		await reads.readThreadWindow(
			ctx,
			{ id: "dm", around: "m1", before: { createdAt, id: "m1" } },
			deps,
		),
	).toMatchObject({ ok: false, problems: [{ code: "invalid_input" }] });
	expect(await reads.readThreadWindow(ctx, { id: "dm", limit: 0 }, deps)).toMatchObject({
		ok: false,
		problems: [{ code: "invalid_input" }],
	});
	expect(await reads.readThreadWindow(ctx, { id: "dm", limit: 81 }, deps)).toMatchObject({
		ok: false,
		problems: [{ code: "invalid_input" }],
	});

	await db.insert(messages).values([
		{
			id: "m1",
			threadId: "dm",
			senderId: SYSTEM_ACTOR_ID,
			type: "plain",
			createdAt,
			clientKey: "k1",
			payload: JSON.stringify({ text: "SECRET_MARKER", redacted: true }),
		},
		{
			id: "m2",
			threadId: "dm",
			senderId: "ast-ada",
			type: "plain",
			createdAt,
			clientKey: "k2",
			payload: JSON.stringify({ format: "svg", text: "<svg>RAW_SVG</svg>" }),
		},
		{
			id: "m3",
			threadId: "dm",
			senderId: "nameless",
			type: "plain",
			createdAt,
			clientKey: "k3",
			payload: "{not-json",
		},
		{
			id: "m4",
			threadId: "dm",
			senderId: "ben",
			type: "plain",
			createdAt,
			clientKey: "k4",
			payload: JSON.stringify({ text: 42 }),
		},
		{
			id: "m5",
			threadId: "dm",
			senderId: "ada",
			type: "plain",
			createdAt,
			clientKey: "k5",
			payload: JSON.stringify({ text: "ok" }),
		},
	]);

	const all = await reads.readThreadWindow(ctx, { id: "dm" }, deps);
	expect(all.ok).toBe(true);
	if (!all.ok) return;
	expect(JSON.stringify(all)).not.toMatch(/SECRET_MARKER|RAW_SVG/);
	expect(all.data.rows.map((r) => [r.id, r.authorName, r.payload])).toEqual([
		["m5", "ada", { text: "ok" }],
		["m4", "ben", { text: "Message" }],
		["m3", "Unknown participant", { text: "Message" }],
		["m2", "Assistant", { text: "Structured message" }],
		["m1", SYSTEM_ACTOR_NAME, { redacted: true }],
	]);

	// Detail also strips payload-marker redaction and survives malformed JSON without 500.
	expect(await reads.readMessage(ctx, { threadId: "dm", messageId: "m1" }, deps)).toMatchObject({
		ok: true,
		data: { message: { authorName: SYSTEM_ACTOR_NAME, payload: { redacted: true } } },
	});
	expect(await reads.readMessage(ctx, { threadId: "dm", messageId: "m3" }, deps)).toMatchObject({
		ok: true,
		data: { message: { authorName: "Unknown participant", payload: { text: "Message" } } },
	});

	// Middle around with limit 1 and limit 3, plus empty before/after edges.
	expect(
		await reads.readThreadWindow(ctx, { id: "dm", around: "m3", limit: 1 }, deps),
	).toMatchObject({
		ok: true,
		data: {
			rows: [{ id: "m3" }],
			older: { id: "m3", createdAt },
			newer: { id: "m3", createdAt },
			headMessageId: "m5",
		},
	});
	expect(
		await reads.readThreadWindow(ctx, { id: "dm", around: "m3", limit: 3 }, deps),
	).toMatchObject({
		ok: true,
		data: {
			rows: [{ id: "m4" }, { id: "m3" }, { id: "m2" }],
			older: { id: "m2", createdAt },
			newer: { id: "m4", createdAt },
			headMessageId: "m5",
		},
	});
	expect(
		await reads.readThreadWindow(ctx, { id: "dm", before: { id: "m1", createdAt } }, deps),
	).toMatchObject({
		ok: true,
		data: { rows: [], older: null, newer: null, headMessageId: "m5" },
	});
	expect(
		await reads.readThreadWindow(ctx, { id: "dm", after: { id: "m5", createdAt } }, deps),
	).toMatchObject({
		ok: true,
		data: { rows: [], older: null, newer: null, headMessageId: "m5" },
	});
});

test("reads only the live resolution linked to a resolved request", async ({ db }) => {
	await seedHuman(db, "ada");
	await seedHuman(db, "ben");
	await seedThreadRow(db, "t", {
		hostKind: "direct",
		hostId: "ada",
		initiatorId: "ada",
		members: ["ada", "ben"],
	});
	const createdAt = "2026-01-01T00:00:00Z";
	await db.insert(messages).values([
		{
			id: "request",
			clientKey: "request",
			threadId: "t",
			senderId: "ada",
			createdAt,
			type: "questionnaire",
			resolvedAt: createdAt,
			payload: "{}",
		},
		{
			id: "reply",
			clientKey: "reply",
			threadId: "t",
			senderId: "ben",
			createdAt,
			type: "answer",
			payload: JSON.stringify({ resolvesMessageId: "request", option: "Day 7" }),
		},
	]);
	const read = (actor = "ada") =>
		reads.readMessage(ctxFor(db, actor), { threadId: "t", messageId: "request" }, threadDeps());
	expect(await read()).toMatchObject({
		ok: true,
		data: { resolution: { authorName: "ben", summary: "Answered: Day 7" } },
	});
	expect(await read("outside")).toMatchObject({ ok: false, problems: [{ code: "not_found" }] });
	await db.update(messages).set({ redactedAt: createdAt }).where(eq(messages.id, "request"));
	expect(await read()).not.toHaveProperty("data.resolution");
	await db.update(messages).set({ redactedAt: null }).where(eq(messages.id, "request"));
	await db
		.update(messages)
		.set({ payload: JSON.stringify({ resolvesMessageId: "request", option: "   " }) })
		.where(eq(messages.id, "reply"));
	expect(await read()).not.toHaveProperty("data.resolution");
	await db
		.update(messages)
		.set({
			redactedAt: createdAt,
			payload: JSON.stringify({ resolvesMessageId: "request", option: "Day 7" }),
		})
		.where(eq(messages.id, "reply"));
	expect(await read()).not.toHaveProperty("data.resolution");
});

test("window preserves visible huddle folding metadata only", async ({ db }) => {
	await seedHuman(db, "ada");
	await seedThreadRow(db, "t", {
		hostKind: "direct",
		hostId: "ada",
		initiatorId: "ada",
		members: ["ada"],
	});
	const startedAt = "2026-10-20T10:00:00.000Z";
	const endedAt = "2026-10-20T10:12:00.000Z";
	const huge = "x".repeat(200);
	const cases: ReadonlyArray<{
		type: string;
		payload: unknown;
		raw?: string;
		redactedAt?: string;
		expected: unknown;
	}> = [
		{
			type: "plain",
			payload: { text: "Transcript", huddle: "h1", secret: "hidden" },
			expected: { text: "Transcript", huddle: "h1" },
		},
		{
			type: "plain",
			payload: { text: "Markdown transcript", format: "markdown", huddle: "h1" },
			expected: { text: "Markdown transcript", huddle: "h1" },
		},
		{
			type: "plain",
			payload: { text: `${"a".repeat(2047)}😀!`, huddle: "h1" },
			expected: { text: "a".repeat(2047), huddle: "h1" },
		},
		{
			type: "huddle",
			payload: { startedAt, endedAt: null, people: ["hidden"] },
			expected: { text: "Structured message", startedAt, endedAt: null },
		},
		{
			type: "huddle",
			payload: { startedAt, endedAt, people: ["hidden"] },
			expected: { text: "Structured message", startedAt, endedAt },
		},
		{
			type: "huddle",
			payload: { startedAt, people: ["hidden"] },
			expected: { text: "Structured message", startedAt },
		},
		{
			type: "huddle",
			payload: { startedAt, endedAt: 42, people: [] },
			expected: { text: "Structured message", startedAt },
		},
		{
			type: "huddle",
			payload: { startedAt: huge, endedAt: "", people: [] },
			expected: { text: "Structured message" },
		},
		{
			type: "huddle",
			payload: { startedAt: "   ", endedAt: huge, people: [] },
			expected: { text: "Structured message" },
		},
		{
			type: "huddle",
			payload: null,
			raw: "{not-json",
			expected: { text: "Structured message" },
		},
		{
			type: "huddle",
			payload: { startedAt, endedAt: null, people: ["hidden"], redacted: true },
			expected: { redacted: true },
		},
		{
			type: "huddle",
			payload: { startedAt, endedAt, people: ["hidden"] },
			redactedAt: endedAt,
			expected: { redacted: true },
		},
		{
			type: "plain",
			payload: { text: "secret", huddle: "hidden", redacted: true },
			expected: { redacted: true },
		},
		{
			type: "plain",
			payload: { text: "secret", huddle: "hidden" },
			redactedAt: endedAt,
			expected: { redacted: true },
		},
		{
			type: "plain",
			payload: { text: "<b>hidden</b>", format: "html", huddle: "hidden" },
			expected: { text: "HTML message" },
		},
		{
			type: "plain",
			payload: { text: "<svg>hidden</svg>", format: "svg", huddle: "hidden" },
			expected: { text: "Structured message" },
		},
		{
			type: "plain",
			payload: { text: "Visible", huddle: 42 },
			expected: { text: "Visible" },
		},
		{
			type: "plain",
			payload: { text: "Visible", huddle: "" },
			expected: { text: "Visible" },
		},
		{
			type: "plain",
			payload: { text: "Visible", huddle: "   " },
			expected: { text: "Visible" },
		},
		{
			type: "plain",
			payload: { text: "Visible", huddle: huge },
			expected: { text: "Visible" },
		},
		{
			type: "answer",
			payload: { option: "Day 7", huddle: "hidden" },
			expected: { text: "Day 7" },
		},
	];
	for (const [i, entry] of cases.entries()) {
		const id = String(i).padStart(2, "0");
		await db.insert(messages).values({
			id,
			threadId: "t",
			senderId: "ada",
			type: entry.type,
			clientKey: id,
			createdAt: "2026-01-01T00:00:00Z",
			redactedAt: entry.redactedAt ?? null,
			payload: entry.raw ?? JSON.stringify(entry.payload),
		});
	}
	const result = await reads.readThreadWindow(ctxFor(db, "ada"), { id: "t" }, threadDeps());
	if (!result.ok) throw new Error(JSON.stringify(result.problems));
	expect(JSON.stringify(result.data)).not.toMatch(/hidden|secret|people|xxxx/);
	expect(result.data.rows.map((row) => row.payload)).toEqual(
		cases.map((c) => c.expected).reverse(),
	);
	expect(result.data.rows.find((row) => row.id === "02")?.truncated).toBe(true);

	// SQL projection itself must never return huddle metadata from redacted rows.
	const rawWindow = await readMessageWindow(db, "t", {}, 40);
	const redactedRows = rawWindow?.rows.filter((row) => row.payload === null) ?? [];
	expect(redactedRows).toHaveLength(4);
	for (const row of redactedRows) {
		expect(row).toMatchObject({
			huddle: null,
			startedAt: null,
			endedAt: null,
			endedAtNull: false,
		});
	}
});

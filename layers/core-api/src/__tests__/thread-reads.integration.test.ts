import { documents, messages, tasks, teams, threads, users } from "@hyperidle/db";
import { eq } from "drizzle-orm";
import { expect } from "vitest";
import { test } from "../__testing__/test-fixtures.js";

const createdAt = "2026-01-01T00:00:00.000Z";
const windowPath = "/api/reads/read_thread_window";
const detailPath = "/api/reads/read_message";

function json(body: object): RequestInit {
	return {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	};
}

test("thread reads validate inputs and require a bound caller", async ({
	app,
	asPerson,
	db,
	requestWithoutAuth,
}) => {
	expect((await requestWithoutAuth(windowPath, json({ id: "dm" }))).status).toBe(401);
	expect(
		(await requestWithoutAuth(detailPath, json({ threadId: "dm", messageId: "m1" }))).status,
	).toBe(401);
	expect((await app.request(windowPath, json({ id: "dm" }))).status).toBe(403);
	expect((await app.request(detailPath, json({ threadId: "dm", messageId: "m1" }))).status).toBe(
		403,
	);
	await db.insert(users).values({
		id: "reader",
		name: "Reader",
		kind: "human",
		role: "founder",
		status: "active",
		createdAt,
	});
	await asPerson("reader");
	for (const selector of [
		{ around: "anchor", before: { createdAt, id: "anchor" } },
		{ around: "anchor", after: { createdAt, id: "anchor" } },
		{ before: { createdAt, id: "a" }, after: { createdAt, id: "b" } },
		{ after: { createdAt: "yesterday", id: "anchor" } },
		{ before: { createdAt } },
		{ limit: 0 },
		{ limit: 81 },
		{ limit: 1.5 },
		{ around: "" },
		{ extra: true },
	]) {
		expect((await app.request(windowPath, json({ id: "dm", ...selector }))).status).toBe(400);
	}
	expect((await app.request(detailPath, json({ threadId: "dm", messageId: "" }))).status).toBe(400);
	expect(
		(await app.request(detailPath, json({ threadId: "dm", messageId: "m1", extra: true }))).status,
	).toBe(400);
	for (const selector of [
		{},
		{ clientKey: "short" },
		{ clientKey: "a".repeat(129) },
		{ clientKey: "invalid/key" },
		{ clientKey: "valid-key", messageId: "m1" },
		{ clientKey: "valid-key", extra: true },
	]) {
		expect((await app.request(detailPath, json({ threadId: "dm", ...selector }))).status).toBe(400);
	}
});

test("thread reads project only visible content for the authenticated caller", async ({
	app,
	asPerson,
	db,
}) => {
	const reader = "reader";
	const owner = "owner";
	const outsider = "outsider";
	await db.insert(users).values(
		[reader, owner, outsider].map((id) => ({
			id,
			name: id,
			kind: "human",
			role: "founder",
			status: "active",
			createdAt,
		})),
	);
	await asPerson(reader);
	const readWindow = (id: string, selectors = {}) =>
		app.request(windowPath, json({ id, ...selectors }));
	const readDetail = (threadId: string, messageId: string) =>
		app.request(detailPath, json({ threadId, messageId }));

	const absent = await readWindow("dm");
	expect(absent.status).toBe(422);
	const absentDm = await absent.text();
	expect(JSON.parse(absentDm)).toMatchObject({ problems: [{ code: "not_found" }] });
	const absentLinked = await (await readWindow("linked")).text();
	const absentDmDetail = await (await readDetail("dm", "m82")).text();
	const absentLinkedDetail = await (await readDetail("linked", "linked-message")).text();

	await db.insert(documents).values({
		id: "doc",
		title: "Synthetic host",
		body: "",
		scopeKind: "factory",
		scopeId: null,
		format: "markdown",
		status: "active",
		updatedBy: owner,
		createdAt,
		updatedAt: createdAt,
	});
	const shared = {
		initiatorId: owner,
		participants: JSON.stringify([reader, owner]),
		lastActiveAt: createdAt,
		createdAt,
	};
	await db.insert(threads).values([
		{ ...shared, id: "dm", hostKind: "user", hostId: owner, title: "Synthetic conversation" },
		{ ...shared, id: "linked", hostKind: "document", hostId: "doc" },
	]);
	const longText = `${"x".repeat(2047)}😀tail`;
	await db.insert(messages).values(
		Array.from({ length: 84 }, (_, i) => ({
			id: `m${String(i).padStart(2, "0")}`,
			senderId: [0, 1, 80, 83].includes(i) ? reader : owner,
			threadId: "dm",
			type: "plain",
			payload: JSON.stringify(
				i === 81
					? { format: "html", text: "<b>HTML_SOURCE</b>" }
					: {
							...(i === 79 ? { redacted: true } : {}),
							text:
								i === 83 || i === 79 ? "REMOVED_CONTENT" : i === 82 ? longText : "Synthetic text",
						},
			),
			clientKey: `client-${i}`,
			createdAt,
			deletedAt: i === 0 ? createdAt : null,
			redactedAt: i === 83 ? createdAt : null,
		})),
	);
	await db.insert(messages).values({
		id: "linked-message",
		senderId: owner,
		threadId: "linked",
		type: "plain",
		payload: JSON.stringify({ text: "Synthetic document comment" }),
		clientKey: "linked-key",
		createdAt,
	});

	const latest = await readWindow("dm");
	expect(latest.status).toBe(200);
	const latestText = await latest.text();
	expect(Buffer.byteLength(latestText)).toBeLessThan(128 * 1024);
	expect(latestText).not.toMatch(/REMOVED_CONTENT|HTML_SOURCE|client-82/);
	const page = JSON.parse(latestText);
	expect(page.data.rows).toHaveLength(40);
	expect(page).toMatchObject({
		ok: true,
		data: {
			thread: { id: "dm", computedTitle: "Synthetic conversation" },
			headMessageId: "m83",
			older: { id: "m44", createdAt },
			newer: null,
		},
	});
	expect(page.data.rows.slice(0, 4)).toMatchObject([
		{ id: "m83", payload: { redacted: true } },
		{
			id: "m82",
			threadId: "dm",
			authorName: owner,
			senderId: owner,
			createdAt,
			type: "plain",
			redactedAt: null,
			resolvedAt: null,
			payload: { text: "x".repeat(2047) },
			truncated: true,
		},
		{ id: "m81" },
		{ id: "m80", clientKey: "client-80" },
	]);
	expect(page.data.rows[4].payload).toEqual({ redacted: true });
	const readByKey = (clientKey: string, threadId = "dm") =>
		app.request(detailPath, json({ threadId, clientKey }));
	const recovered = await readByKey("client-1");
	expect(recovered.status).toBe(200);
	expect(await recovered.json()).toMatchObject({
		ok: true,
		data: { message: { id: "m01", clientKey: "client-1", payload: { text: "Synthetic text" } } },
	});
	for (const [key, threadId] of [
		["client-82", "dm"],
		["unknown-key", "dm"],
		["client-1", "linked"],
	] as const) {
		const unmatched = await readByKey(key, threadId);
		expect(unmatched.status).toBe(200);
		expect(await unmatched.json()).toEqual({ ok: true, data: { message: null } });
	}
	const deleted = await readByKey("client-0");
	expect(deleted.status).toBe(422);
	expect(await deleted.json()).toMatchObject({ problems: [{ code: "not_found" }] });
	const redacted = await readByKey("client-83");
	expect(redacted.status).toBe(200);
	const redactedText = await redacted.text();
	expect(redactedText).not.toContain("REMOVED_CONTENT");
	expect(JSON.parse(redactedText).data.message.payload).toEqual({ redacted: true });

	const removed = await readDetail("dm", "m79");
	expect((await removed.json()).data.message.payload).toEqual({ redacted: true });
	const older = await readWindow("dm", { before: page.data.older, limit: 80 });
	expect(older.status).toBe(200);
	expect((await older.json()).data.rows.map(({ id }: { id: string }) => id)).toEqual(
		Array.from({ length: 43 }, (_, i) => `m${String(43 - i).padStart(2, "0")}`),
	);
	const detail = await readDetail("dm", "m82");
	expect(detail.status).toBe(200);
	expect(await detail.json()).toMatchObject({
		ok: true,
		data: { message: { id: "m82", payload: { text: longText } } },
	});
	expect(await (await readDetail("dm", "m83")).text()).not.toContain("REMOVED_CONTENT");

	const missing = await readWindow("dm", { around: "m00" });
	expect(missing.status).toBe(422);
	expect(await missing.json()).toMatchObject({ problems: [{ code: "anchor_missing" }] });

	const missingDetail = await readDetail("dm", "m00");
	expect(missingDetail.status).toBe(422);
	const detailNotFound = await missingDetail.text();
	expect(JSON.parse(detailNotFound)).toMatchObject({ problems: [{ code: "not_found" }] });
	expect(await (await readDetail("dm", "linked-message")).text()).toBe(detailNotFound);

	const linkedWindow = await readWindow("linked");
	expect(linkedWindow.status).toBe(200);
	expect(await linkedWindow.json()).toMatchObject({
		ok: true,
		data: { thread: { id: "linked", computedTitle: "Synthetic host" } },
	});
	expect((await readDetail("linked", "linked-message")).status).toBe(200);

	// Team/task thread resolves task title via buildThreadReadDeps.taskTitles,
	// structured messages return safe preview in window and full payload in detail,
	// and around/after + offset ISO timestamps work over HTTP.
	await db.insert(teams).values({ id: "team-1", name: "Core", createdAt });
	await db.insert(threads).values({
		...shared,
		id: "task-thread",
		hostKind: "team",
		hostId: "team-1",
	});
	await db.insert(tasks).values({
		id: "task-1",
		teamId: "team-1",
		title: "Trial email",
		state: "in_progress",
		threadId: "task-thread",
		createdAt,
		updatedAt: createdAt,
	});
	const reviewPayload = { title: "Trial email", reasoning: ["Names billing day"] };
	await db.insert(messages).values([
		{
			id: "t1",
			senderId: owner,
			threadId: "task-thread",
			type: "review",
			payload: JSON.stringify(reviewPayload),
			clientKey: "task-k1",
			createdAt,
		},
		{
			id: "t2",
			senderId: reader,
			threadId: "task-thread",
			type: "plain",
			payload: JSON.stringify({ text: "Follow-up" }),
			clientKey: "task-k2",
			createdAt: "2026-01-01T00:00:01.000Z",
		},
	]);
	const taskWindow = await readWindow("task-thread", { around: "t1", limit: 1 });
	expect(taskWindow.status).toBe(200);
	const taskPage = await taskWindow.json();
	expect(taskPage).toMatchObject({
		ok: true,
		data: {
			thread: { id: "task-thread", computedTitle: "Trial email" },
			rows: [{ id: "t1", type: "review", payload: { text: "Trial email" } }],
			older: null,
			newer: { id: "t1", createdAt },
			headMessageId: "t2",
		},
	});
	const taskAfter = await readWindow("task-thread", { after: taskPage.data.newer });
	expect(taskAfter.status).toBe(200);
	expect(await taskAfter.json()).toMatchObject({
		ok: true,
		data: {
			rows: [{ id: "t2", clientKey: "task-k2" }],
			older: { id: "t2", createdAt: "2026-01-01T00:00:01.000Z" },
			newer: null,
		},
	});
	const reviewDetail = await readDetail("task-thread", "t1");
	expect(reviewDetail.status).toBe(200);
	expect(await reviewDetail.json()).toMatchObject({
		ok: true,
		data: { message: { id: "t1", type: "review", payload: reviewPayload } },
	});

	await db
		.update(documents)
		.set({ scopeKind: "user", scopeId: owner })
		.where(eq(documents.id, "doc"));
	expect(await (await readWindow("linked")).text()).toBe(absentLinked);
	expect(await (await readDetail("linked", "linked-message")).text()).toBe(absentLinkedDetail);
	expect(await (await readByKey("client-1", "linked")).text()).toBe(absentLinkedDetail);

	await db
		.update(messages)
		.set({
			payload: JSON.stringify({ format: "html", text: "x".repeat(8 * 1024 * 1024) }),
		})
		.where(eq(messages.id, "m82"));
	const oversized = await readDetail("dm", "m82");
	expect(oversized.status).toBe(422);
	expect(await oversized.json()).toMatchObject({ problems: [{ code: "message_too_large" }] });

	// Access check precedes size check: outsider gets not_found, not message_too_large.
	await asPerson(outsider);
	const deniedKey = await readByKey("client-1");
	expect(deniedKey.status).toBe(422);
	expect(await deniedKey.text()).toBe(absentDmDetail);
	expect(await (await readWindow("dm", { around: "m00" })).text()).toBe(absentDm);
	expect(await (await readDetail("dm", "m82")).text()).toBe(absentDmDetail);

	// Redacted oversized message returns redacted placeholder instead of leaking size.
	await asPerson(reader);
	await db.update(messages).set({ redactedAt: createdAt }).where(eq(messages.id, "m82"));
	const redactedHuge = await readDetail("dm", "m82");
	expect(redactedHuge.status).toBe(200);
	expect(await redactedHuge.json()).toMatchObject({
		ok: true,
		data: { message: { id: "m82", payload: { redacted: true } } },
	});

	await db.update(threads).set({ deletedAt: createdAt }).where(eq(threads.id, "dm"));
	expect(await (await readWindow("dm")).text()).toBe(absentDm);
	expect(await (await readDetail("dm", "m82")).text()).toBe(absentDmDetail);
	expect(await (await readByKey("client-1")).text()).toBe(absentDmDetail);
});

test("HTTP window includes huddle folding metadata", async ({ app, asPerson, db }) => {
	await db.insert(users).values({
		id: "reader",
		name: "Reader",
		kind: "human",
		role: "founder",
		status: "active",
		createdAt,
	});
	await asPerson("reader");
	await db.insert(threads).values({
		id: "folds",
		hostKind: "user",
		hostId: "reader",
		initiatorId: "reader",
		participants: JSON.stringify(["reader"]),
		lastActiveAt: createdAt,
		createdAt,
	});
	const startedAt = "2026-10-20T10:00:00.000Z";
	const endedAt = "2026-10-20T10:12:00.000Z";
	await db.insert(messages).values(
		[
			{
				id: "h1",
				type: "huddle",
				payload: JSON.stringify({ startedAt, endedAt: null, people: ["private"] }),
			},
			{
				id: "h2",
				type: "huddle",
				payload: JSON.stringify({ startedAt, endedAt, people: ["private"] }),
			},
			{
				id: "h3",
				type: "huddle",
				payload: JSON.stringify({ startedAt, people: ["private"] }),
			},
			{
				id: "h4",
				type: "huddle",
				redactedAt: endedAt,
				payload: JSON.stringify({ startedAt, endedAt, people: ["private"] }),
			},
			{
				id: "t1",
				type: "plain",
				payload: JSON.stringify({ text: "Transcript", huddle: "h1", secret: "private" }),
			},
			{
				id: "t2",
				type: "plain",
				payload: JSON.stringify({ text: "Removed", huddle: "h1", redacted: true }),
			},
		].map((row) => ({
			...row,
			threadId: "folds",
			senderId: "reader",
			clientKey: row.id,
			createdAt,
		})),
	);
	const response = await app.request(windowPath, json({ id: "folds" }));
	expect(response.status).toBe(200);
	const raw = await response.text();
	expect(Buffer.byteLength(raw)).toBeLessThan(128 * 1024);
	expect(raw).not.toMatch(/private|Removed|people/);
	const body = JSON.parse(raw);
	expect(
		body.data.rows.map((row: { id: string; payload: unknown }) => [row.id, row.payload]),
	).toEqual([
		["t2", { redacted: true }],
		["t1", { text: "Transcript", huddle: "h1" }],
		["h4", { redacted: true }],
		["h3", { text: "Structured message", startedAt }],
		["h2", { text: "Structured message", startedAt, endedAt }],
		["h1", { text: "Structured message", startedAt, endedAt: null }],
	]);
});

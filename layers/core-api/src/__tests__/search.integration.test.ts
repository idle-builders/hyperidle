/**
 * Search backend integration tests.
 */

import {
	agentSessions,
	changes,
	documents,
	type HyperIdleDb,
	inbox,
	messages,
	tasks,
	teams,
	threads,
	users,
} from "@hyperidle/db";
import { eq } from "drizzle-orm";
import { describe, expect, vi } from "vitest";
import { test } from "../__testing__/test-fixtures.js";

const TEST_API_KEY = "test-key-search";
const NOW = new Date().toISOString();

function authHeaders(extra?: Record<string, string>): Record<string, string> {
	return { "X-API-Key": TEST_API_KEY, "Content-Type": "application/json", ...extra };
}

/** Seed a user row — required as sender for messages FK */
async function seedUser(db: HyperIdleDb, id: string): Promise<void> {
	await db.insert(users).values({
		id,
		kind: "human",
		name: `User ${id}`,
		role: "founder",
		status: "active",
		createdAt: NOW,
	});
}

/** Seed a thread with a first message that provides the title */
async function seedThread(
	db: HyperIdleDb,
	opts: {
		threadId: string;
		senderId: string;
		hostKind: string;
		hostId: string;
		/** participants JSON string array containing the userId who will query */
		participants: string;
		firstMessageText: string;
		latestMessageText?: string;
	},
): Promise<void> {
	await db.insert(threads).values({
		id: opts.threadId,
		hostKind: opts.hostKind,
		hostId: opts.hostId,
		initiatorId: opts.senderId,
		participants: opts.participants,
		lastActiveAt: NOW,
		createdAt: NOW,
	});

	// First message — title source
	await db.insert(messages).values({
		id: `${opts.threadId}-msg-1`,
		senderId: opts.senderId,
		threadId: opts.threadId,
		type: "plain",
		payload: JSON.stringify({ text: opts.firstMessageText }),
		clientKey: `${opts.threadId}-ck-1`,
		createdAt: NOW,
	});

	if (opts.latestMessageText) {
		// Latest message — snippet source (later createdAt)
		const laterNow = new Date(Date.now() + 1000).toISOString();
		await db.insert(messages).values({
			id: `${opts.threadId}-msg-2`,
			senderId: opts.senderId,
			threadId: opts.threadId,
			type: "plain",
			payload: JSON.stringify({ text: opts.latestMessageText }),
			clientKey: `${opts.threadId}-ck-2`,
			createdAt: laterNow,
		});
	}
}

/** Seed a team + teamMembers row (required as FK for bets) */
async function seedTeam(db: HyperIdleDb, teamId: string, teamName: string): Promise<void> {
	await db.insert(teams).values({
		id: teamId,
		name: teamName,
		createdAt: NOW,
	});
}

/** Seed a root task (replaces seedBet) */
async function seedRootTask(
	db: HyperIdleDb,
	taskId: string,
	teamId: string,
	title: string,
	_state = "in_progress",
): Promise<void> {
	await db.insert(threads).values({
		id: `thr-${taskId}`,
		hostKind: "team",
		hostId: teamId,
		initiatorId: "system:propagation",
		participants: "[]",
		lastActiveAt: NOW,
		createdAt: NOW,
	});
	await db.insert(tasks).values({
		threadId: `thr-${taskId}`,
		id: taskId,
		parentTaskId: null,
		teamId,
		title,
		state: "in_progress",
		createdAt: NOW,
		updatedAt: NOW,
	});
}

/** Seed a document with optional fabric row */
async function seedDocument(
	db: HyperIdleDb,
	opts: {
		id: string;
		title: string;
		body: string;
		scopeKind: string;
		updatedBy: string;
		status?: string;
	},
): Promise<void> {
	await db.insert(documents).values({
		id: opts.id,
		title: opts.title,
		body: opts.body,
		format: "markdown",
		status: opts.status ?? "active",
		scopeKind: opts.scopeKind,
		updatedBy: opts.updatedBy,
		version: 1,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

describe("GET /api/search — search backend", () => {
	test("returns 400 when q parameter is missing", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/search", { headers: authHeaders() });
		expect(res.status).toBe(400);
		const body = (await res.json()) as Record<string, unknown>;
		expect(body.error).toBeTruthy();
		vi.unstubAllEnvs();
	});

	test("returns 400 for empty query string", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/search?q=", { headers: authHeaders() });
		expect(res.status).toBe(400);
		vi.unstubAllEnvs();
	});

	test("returns 400 for whitespace-only query", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/search?q=%20%20%20", { headers: authHeaders() });
		expect(res.status).toBe(400);
		vi.unstubAllEnvs();
	});

	test("returns empty grouped results for non-matching query", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/search?q=xyzzy_no_match_ever", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			conversations: unknown[];
			work: unknown[];
			documents: unknown[];
		};
		expect(body.conversations).toHaveLength(0);
		expect(body.work).toHaveLength(0);
		expect(body.documents).toHaveLength(0);
		vi.unstubAllEnvs();
	});

	test("a matching conversation shows the message that matched, not its latest", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		// The auth middleware resolves userId from the API key. When using the
		// stateless fallback (no db user lookup), userId defaults to "api-key-user".
		// We include that ID in participants so the thread passes the auth boundary.
		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedThread(db, {
			threadId: "th-conv-1",
			senderId: userId,
			hostKind: "user",
			hostId: userId,
			participants: JSON.stringify([userId]),
			firstMessageText: "Planning the widget deployment",
			latestMessageText: "Deployment is ready for review",
		});

		const res = await app.request("/api/search?q=widget+deployment", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			conversations: Array<{ id: string; title: string; snippet: string; at: string }>;
			work: unknown[];
			documents: unknown[];
		};

		expect(body.conversations).toHaveLength(1);
		const conv = body.conversations[0];
		expect(conv).toBeDefined();
		expect(conv?.id).toBe("th-conv-1");
		expect(conv?.title).toBe("Planning the widget deployment");
		expect(conv?.snippet).toBe("Planning the widget deployment");
		expect(conv?.at).toBe(NOW);
		vi.unstubAllEnvs();
	});

	test("an app finds by what it says about itself and opens beside where it was made, never where you cannot read", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedUser(db, "someone-else");
		const page = (title: string) =>
			`<!doctype html><html><head><title>${title}</title><meta name="description" content="Pick a zebra plan"></head><body><p>hi</p></body></html>`;
		for (const [threadId, who, title] of [
			["th-app-mine", userId, "Zebra plans"],
			["th-app-theirs", "someone-else", "Zebra secret"],
		] as const) {
			await seedThread(db, {
				threadId,
				senderId: who,
				hostKind: "user",
				hostId: who,
				participants: JSON.stringify([who]),
				firstMessageText: "Here it is",
			});
			await db.insert(messages).values({
				id: `${threadId}-app`,
				senderId: who,
				threadId,
				type: "plain",
				payload: JSON.stringify({ text: page(title), format: "html" }),
				clientKey: `${threadId}-ck-app`,
				createdAt: NOW,
			});
		}
		await db.insert(documents).values({
			id: "doc-app-zebra",
			title: "Zebra calculator",
			body: page("Zebra calculator"),
			format: "html",
			status: "active",
			scopeKind: "user",
			scopeId: userId,
			parentKind: "thread",
			parentId: "th-app-mine",
			updatedBy: userId,
			version: 1,
			createdAt: NOW,
			updatedAt: NOW,
		});

		const res = await app.request("/api/search?q=zebra", { headers: authHeaders() });
		const body = (await res.json()) as {
			conversations: { id: string; snippet: string }[];
			documents: unknown[];
			apps: { kind: string; id: string; title: string; snippet: string; on: unknown }[];
		};
		expect(body.apps.map((a) => [a.kind, a.id, a.title, a.snippet, a.on]).sort()).toEqual(
			[
				[
					"document",
					"doc-app-zebra",
					"Zebra calculator",
					"Pick a zebra plan",
					{ kind: "thread", id: "th-app-mine" },
				],
				[
					"message",
					"th-app-mine-app",
					"Zebra plans",
					"Pick a zebra plan",
					{ kind: "thread", id: "th-app-mine" },
				],
			].sort(),
		);
		expect(body.documents).toEqual([]);
		expect(body.conversations.map((c) => [c.id, c.snippet])).toEqual([
			["th-app-mine", "Pick a zebra plan"],
		]);
		vi.unstubAllEnvs();
	});

	test("excludes conversations where current user is not a participant", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		const otherUserId = "other-user-999";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedUser(db, otherUserId);

		// Thread owned by otherUser — userId not in participants
		await seedThread(db, {
			threadId: "th-excluded",
			senderId: otherUserId,
			hostKind: "user",
			hostId: otherUserId,
			participants: JSON.stringify([otherUserId]),
			firstMessageText: "Secret planning document alpha",
		});

		const res = await app.request("/api/search?q=Secret+planning+document", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as { conversations: unknown[] };
		// The thread exists in DB but user is not a participant — must not appear
		expect(body.conversations).toHaveLength(0);
		vi.unstubAllEnvs();
	});

	test("a matching root task names its team", async ({ app, db }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		await seedTeam(db, "team-a", "Alpha Team");
		await seedRootTask(db, "task-search-1", "team-a", "Deploy the authentication module");

		const res = await app.request("/api/search?q=authentication+module", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			work: Array<{ id: string; title: string; team: string; snippet: string }>;
		};

		expect(body.work).toHaveLength(1);
		const workItem = body.work[0];
		expect(workItem).toBeDefined();
		expect(workItem?.id).toBe("task-search-1");
		expect(workItem?.title).toBe("Deploy the authentication module");
		expect(workItem?.team).toBe("Alpha Team");
		expect(workItem?.snippet).toBe("Deploy the authentication module");
		vi.unstubAllEnvs();
	});

	// ---------------------------------------------------------------------
	// A `killed` root task must still be findable here. This route shares the
	// `work.list(..., { text })` primitive with the DEPENDENCY PICKER (`GET
	// /api/tasks?q=`, covered by `task-search.integration.test.ts`), which
	// excludes killed tasks — excluding `killed` unconditionally in that
	// shared primitive would also hide it here.
	// ---------------------------------------------------------------------
	test("a killed root task is still returned by global search", async ({ app, db }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		await seedTeam(db, "team-killed", "Killed Team");
		await db.insert(threads).values({
			id: `thr-${"task-search-killed"}`,
			hostKind: "team",
			hostId: "team-killed",
			initiatorId: "system:propagation",
			participants: "[]",
			lastActiveAt: NOW,
			createdAt: NOW,
		});
		await db.insert(tasks).values({
			threadId: `thr-${"task-search-killed"}`,
			id: "task-search-killed",
			parentTaskId: null,
			teamId: "team-killed",
			title: "Retired payments migration",
			state: "killed",
			createdAt: NOW,
			updatedAt: NOW,
		});

		const res = await app.request("/api/search?q=payments+migration", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			work: Array<{ id: string }>;
		};

		expect(body.work.map((w) => w.id)).toContain("task-search-killed");
		vi.unstubAllEnvs();
	});

	test("a matching document shows the stretch of its body that matched", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedDocument(db, {
			id: "ki-search-1",
			title: "Onboarding checklist for new engineers",
			body: "Step 1: Read the docs",
			scopeKind: "factory",
			updatedBy: userId,
		});

		const res = await app.request("/api/search?q=read+the+docs", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			documents: Array<{ id: string; title: string; snippet: string }>;
		};

		expect(body.documents).toHaveLength(1);
		const doc = body.documents[0];
		expect(doc).toBeDefined();
		expect(doc?.id).toBe("ki-search-1");
		expect(doc?.title).toContain("Onboarding");
		expect(doc?.snippet).toBe("Step 1: Read the docs");
		vi.unstubAllEnvs();
	});

	test("excludes user-scoped documents belonging to another user", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		const otherUserId = "other-ki-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedUser(db, otherUserId);

		// Private document owned by another user
		await seedDocument(db, {
			id: "ki-private-1",
			title: "Private note about secret strategy",
			body: "Do not share",
			scopeKind: "user",
			updatedBy: otherUserId,
		});

		const res = await app.request("/api/search?q=Private+note+about+secret", {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as { documents: unknown[] };
		// The item exists in DB but belongs to another user's private scope — must not appear
		expect(body.documents).toHaveLength(0);
		vi.unstubAllEnvs();
	});

	test("returns results across all three categories for a broad query", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);

		// Conversation matching "release"
		await seedThread(db, {
			threadId: "th-release",
			senderId: userId,
			hostKind: "bet",
			hostId: "bet-release-1",
			participants: JSON.stringify([userId]),
			firstMessageText: "Release planning discussion",
		});

		// Root task matching "release"
		await seedTeam(db, "team-b", "Beta Team");
		await seedRootTask(db, "task-release-1", "team-b", "Release the v2 feature");

		// Documents matching "release"
		await seedDocument(db, {
			id: "ki-release-1",
			title: "Release process guide",
			body: "How to do releases",
			scopeKind: "factory",
			updatedBy: userId,
		});

		const res = await app.request("/api/search?q=release", { headers: authHeaders() });
		expect(res.status).toBe(200);
		const body = (await res.json()) as {
			conversations: unknown[];
			work: unknown[];
			documents: unknown[];
		};

		expect(body.conversations.length).toBeGreaterThanOrEqual(1);
		expect(body.work.length).toBeGreaterThanOrEqual(1);
		expect(body.documents.length).toBeGreaterThanOrEqual(1);
		vi.unstubAllEnvs();
	});

	test("limits results to 5 per category even when more matches exist", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedTeam(db, "team-cap", "Cap Team");

		// Seed 7 root tasks that all match "captest"
		for (let i = 1; i <= 7; i++) {
			await seedRootTask(db, `task-cap-${i}`, "team-cap", `Captest task number ${i}`);
		}

		const res = await app.request("/api/search?q=Captest", { headers: authHeaders() });
		expect(res.status).toBe(200);
		const body = (await res.json()) as { work: unknown[] };
		expect(body.work.length).toBeLessThanOrEqual(5);
		vi.unstubAllEnvs();
	});

	test("escapes LIKE wildcards so % does not match all rows", async ({ app, db, asPerson }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedTeam(db, "team-escape", "Escape Team");

		// Root task that should NOT match a query of "%" (wildcard)
		await seedRootTask(db, "task-escape-1", "team-escape", "Unrelated task title");

		// Query with raw `%` — must not match all rows
		const res = await app.request("/api/search?q=%25", { headers: authHeaders() });
		expect(res.status).toBe(200);
		const body = (await res.json()) as { work: unknown[] };
		// "%" should match items literally containing "%" in title
		// "Unrelated task title" does NOT contain "%" — so it must not be returned
		expect(body.work).toHaveLength(0);
		vi.unstubAllEnvs();
	});

	test("escapes LIKE wildcards so _ does not match single characters", async ({
		app,
		db,
		asPerson,
	}) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);

		const userId = "api-key-user";
		await seedUser(db, userId);
		await asPerson(userId);
		await seedTeam(db, "team-escape2", "Escape Team 2");

		// Seed tasks
		await seedRootTask(db, "task-escape-2", "team-escape2", "Short task title");
		await seedRootTask(db, "task-escape-3", "team-escape2", "Longer task title here");

		// Query "_" — should match literal underscore, not any single char
		const res = await app.request("/api/search?q=_", { headers: authHeaders() });
		expect(res.status).toBe(200);
		const body = (await res.json()) as { work: unknown[] };
		// Neither task title contains literal "_" → 0 results
		expect(body.work).toHaveLength(0);
		vi.unstubAllEnvs();
	});

	test("rejects queries longer than 200 characters with 400", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const longQuery = "a".repeat(201);
		const res = await app.request(`/api/search?q=${encodeURIComponent(longQuery)}`, {
			headers: authHeaders(),
		});
		expect(res.status).toBe(400);
		vi.unstubAllEnvs();
	});

	test("accepts queries of exactly 200 characters", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const maxQuery = "a".repeat(200);
		const res = await app.request(`/api/search?q=${encodeURIComponent(maxQuery)}`, {
			headers: authHeaders(),
		});
		expect(res.status).toBe(200);
		vi.unstubAllEnvs();
	});
});

test("finds participant titles and app metadata with literal matching and stable IDs", async ({
	app,
	db,
	asPerson,
}) => {
	vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
	const member = "search-reader";
	const outsider = "search-read";
	await seedUser(db, member);
	await seedUser(db, outsider);
	await seedTeam(db, "search-team", "Search Team");
	await db.insert(documents).values({
		id: "private-host",
		title: "Personal note",
		body: "",
		scopeKind: "user",
		scopeId: member,
		format: "markdown",
		status: "active",
		updatedBy: member,
		createdAt: NOW,
		updatedAt: NOW,
	});
	const hosts = [
		["d-factory", "factory", "factory"],
		["c-document", "document", "private-host"],
		["b-team", "team", "search-team"],
		["a-direct", "user", member],
		["0-content", "user", member],
	] as const;
	for (const [id, hostKind, hostId] of hosts) {
		await db.insert(threads).values({
			id,
			hostKind,
			hostId,
			title: id === "0-content" ? null : "Launch 100%_ready #42",
			initiatorId: member,
			participants: JSON.stringify([member]),
			lastActiveAt: NOW,
			createdAt: NOW,
		});
	}
	const entries = [
		...Array.from({ length: 155 }, (_, index) => ({
			id: `repeat-${index}`,
			payload: '{"text":"Follow-up #42"}',
		})),
		...Array.from({ length: 51 }, (_, index) => ({
			id: `code-${index}`,
			payload: JSON.stringify({
				format: "html",
				text: "<title>Other app</title><script>Release(); Readiness()</script>",
			}),
			createdAt: "2025-01-02T00:00:00Z",
		})),
		{
			id: "first",
			payload: '{"text":"First live message 20%_ready"}',
			createdAt: "2024-12-31T00:00:00Z",
		},
		{
			id: "app",
			payload: JSON.stringify({
				format: "html",
				text: '<title>Release &amp; Notes</title><meta name="description" content="Readiness review"><script>codeonly()</script>',
			}),
		},
		{ id: "malformed", payload: '{"format":"html","text":"brokenonly"' },
		{ id: "redacted", payload: '{"text":"removedonly"}', redactedAt: NOW },
		{ id: "marker", payload: '{"text":"removedonly","redacted":true}' },
		{ id: "deleted", payload: '{"text":"removedonly"}', deletedAt: NOW },
	];
	await db.insert(messages).values(
		entries.map((entry) => ({
			senderId: member,
			threadId: "0-content",
			type: "plain",
			clientKey: entry.id,
			createdAt: "2025-01-01T00:00:00Z",
			...entry,
		})),
	);
	async function find(query: string) {
		const response = await app.request(`/api/search?q=${encodeURIComponent(query)}`, {
			headers: authHeaders(),
		});
		expect(response.status).toBe(200);
		return (await response.json()) as {
			conversations: Array<{ id: string; title: string; snippet: string }>;
			apps: Array<{ id: string; title: string; snippet: string }>;
		};
	}
	await asPerson(member);
	const titled = ["a-direct", "b-team", "c-document", "d-factory"];
	expect((await find("Launch 100%_ready")).conversations.map((hit) => hit.id)).toEqual(titled);
	expect((await find("Follow-up")).conversations.map((hit) => hit.id)).toEqual(["0-content"]);
	expect((await find("#42")).conversations.map((hit) => hit.id)).toEqual(["0-content", ...titled]);
	expect((await find("Readiness review")).conversations).toMatchObject([
		{ id: "0-content", title: "First live message 20%_ready", snippet: "Readiness review" },
	]);
	expect((await find("20%_ready")).conversations).toMatchObject([{ id: "0-content" }]);
	expect((await find("Release & Notes")).apps).toMatchObject([
		{ id: "app", title: "Release & Notes", snippet: "Release & Notes" },
	]);
	for (const query of ["format", "codeonly", "brokenonly", "removedonly", "100__ready"]) {
		expect(await find(query)).toMatchObject({ conversations: [], apps: [] });
	}
	await asPerson(outsider);
	for (const query of ["Launch 100%_ready", "Readiness review"]) {
		expect(await find(query)).toMatchObject({ conversations: [], apps: [] });
	}
	vi.unstubAllEnvs();
});

test("document access controls joined conversation hits, saved inbox payloads and task links", async ({
	app,
	db,
	asPerson,
}) => {
	const reader = "former-reader";
	const owner = "doc-owner";
	await seedUser(db, reader);
	await seedUser(db, owner);
	await seedTeam(db, "test-team", "Test");
	await asPerson(reader);
	await db.insert(documents).values({
		id: "host",
		title: "Host",
		body: "",
		scopeKind: "factory",
		scopeId: null,
		format: "markdown",
		status: "active",
		updatedBy: owner,
		createdAt: NOW,
		updatedAt: NOW,
	});
	const threadId = "joined";
	await seedThread(db, {
		threadId,
		senderId: owner,
		hostKind: "document",
		hostId: "host",
		participants: JSON.stringify([reader, owner]),
		firstMessageText: "Secretword",
	});
	await db.insert(messages).values({
		id: "app-hit",
		threadId,
		senderId: owner,
		type: "plain",
		clientKey: "app-hit",
		createdAt: NOW,
		payload: JSON.stringify({ format: "html", text: "<title>Secretword</title>" }),
	});
	await db.insert(changes).values({
		id: "saved",
		object: "thread",
		objectId: threadId,
		kind: "message",
		actor: owner,
		after: JSON.stringify({ payload: { text: "Secretword" } }),
		at: NOW,
	});
	await db.insert(inbox).values({
		id: "notice",
		userId: reader,
		reason: "message",
		changeId: "saved",
		key: "notice",
		objectId: threadId,
		createdAt: NOW,
	});
	const post = (action: string, input: object) =>
		app.request(`/api/actions/${action}`, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(input),
		});
	await db.insert(agentSessions).values([
		{
			id: "work",
			agentId: owner,
			threadId,
			state: "ended",
			handoverNotes: "Secretword",
			endedAt: NOW,
		},
		{
			id: "prior",
			agentId: owner,
			state: "ended",
			handoverNotes: "Older",
			endedAt: "2000-01-01T00:00:00.000Z",
		},
	]);
	const latest = async () =>
		(await post("search_sessions", { agentId: owner, withHandoverNotes: true, limit: 1 })).json();
	expect(await latest()).toMatchObject({ ok: true, data: [{ id: "work" }] });
	const sessions = async () => (await post("search_sessions", { threadId })).json();
	expect(await sessions()).toMatchObject({ ok: true, data: [{ handoverNotes: "Secretword" }] });
	const find = async () => (await app.request("/api/search?q=Secretword")).json();
	expect(await find()).toMatchObject({
		conversations: [{ id: threadId }],
		apps: [{ id: "app-hit" }],
	});
	expect(await (await post("open_user", {})).text()).toContain("Secretword");
	expect((await post("open_thread", { id: threadId })).status).toBe(200);
	await db
		.update(documents)
		.set({ scopeKind: "user", scopeId: owner })
		.where(eq(documents.id, "host"));
	expect.soft(await find()).toMatchObject({ conversations: [], apps: [] });
	expect(await sessions()).toMatchObject({ ok: true, data: [] });
	expect(await latest()).toMatchObject({ ok: true, data: [{ id: "prior" }] });
	await db.insert(inbox).values(
		Array.from({ length: 51 }, (_, i) => ({
			id: `older-${i}`,
			key: `older-${i}`,
			userId: reader,
			reason: "message",
			changeId: i === 0 ? null : "saved",
			objectId: i === 0 ? "accessible" : threadId,
			createdAt: i === 0 ? "2000-01-01T00:00:00.000Z" : NOW,
		})),
	);
	const self = await post("open_user", {});
	expect(self.status).toBe(200);
	const body = await self.text();
	expect.soft(body).not.toContain("Secretword");
	expect.soft(body).toContain("accessible");
	expect.soft((await post("open_thread", { id: threadId })).status).toBe(422);
	expect
		.soft((await post("edit_task", { teamId: "test-team", title: "Unrelated", threadId })).status)
		.toBe(422);
	expect(await db.select().from(tasks)).toEqual([]);
	await asPerson(owner);
	expect((await post("open_thread", { id: threadId })).status).toBe(200);
	await db.insert(users).values({
		id: "owned",
		kind: "ai",
		role: "assistant",
		agentCategory: "individual",
		ownerUserId: owner,
		name: "Owned",
		status: "active",
		createdAt: NOW,
	});
	await db.update(documents).set({ scopeId: "owned" }).where(eq(documents.id, "host"));
	expect((await post("open_thread", { id: threadId })).status).toBe(200);
	expect(await find()).toMatchObject({
		conversations: [{ id: threadId }],
		apps: [{ id: "app-hit" }],
	});
});

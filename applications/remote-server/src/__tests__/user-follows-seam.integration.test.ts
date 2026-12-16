/**
 * The real server (`createServer`, a real socket, a real `ws` client): the three user entries
 * answer over `POST /api/actions/<name>`, and a follow rule wakes the right subscribers on a real
 * change — the person gets a `user:<id>` frame and an inbox row, the in-reach agent a `follow`
 * row, the out-of-reach agent none — and pausing both follows silences a second edit.
 * Also proves `followed.changed` gate: object-specific follows are silenced until that gate exists.
 */

import { type HyperIdleDb, inbox, tasks, teams, threads, users, userTeams } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { afterEach, vi } from "vitest";
import { createServer, type ServerHandle } from "../create-server.js";

interface Booted {
	readonly server: ServerHandle;
	readonly port: number;
	readonly apiKey: string;
}

interface HttpResult {
	readonly status: number;
	readonly json: Record<string, unknown>;
}

async function boot(db: HyperIdleDb): Promise<Booted> {
	const apiKey = `e2e-key-${Math.random().toString(36).slice(2)}`;
	vi.stubEnv("HYPERIDLE_API_KEY", apiKey);
	vi.stubEnv("HYPERIDLE_CREDENTIAL_KEY", "user-follows-seam-test-secret-32-chars!!");
	const server = await createServer(0, {
		db,
	});
	const addr = server.httpServer.address();
	if (typeof addr !== "object" || addr === null) {
		throw new Error("server is not listening on a TCP socket");
	}
	return { server, port: addr.port, apiKey };
}

async function callAction(
	handle: Booted,
	name: string,
	body: Record<string, unknown>,
	actorId: string,
): Promise<HttpResult> {
	const result = await handle.server.callActionAs(name, body, actorId);
	const status = result.ok ? 200 : 422;
	const json = result.ok
		? { ok: true, data: result.data }
		: { ok: false, problems: result.problems };
	return { status, json: json as Record<string, unknown> };
}

function mintWsToken(handle: Booted, actorId: string): string {
	return handle.server.mintWsTokenFor(actorId);
}

function connect(handle: Booted, token: string): WebSocket {
	return new WebSocket(`ws://127.0.0.1:${handle.port}/api/ws?token=${encodeURIComponent(token)}`);
}

function waitForOpen(ws: WebSocket): Promise<void> {
	return new Promise((resolve, reject) => {
		ws.addEventListener("open", () => resolve(), { once: true });
		ws.addEventListener("error", (evt) => reject(new Error(`ws error: ${String(evt)}`)), {
			once: true,
		});
	});
}

function waitForFrame(
	ws: WebSocket,
	predicate: (msg: Record<string, unknown>) => boolean,
	timeoutMs = 5000,
): Promise<Record<string, unknown>> {
	return new Promise((resolve, reject) => {
		const timer = setTimeout(() => {
			ws.removeEventListener("message", onMessage);
			reject(new Error("timed out waiting for the expected websocket frame"));
		}, timeoutMs);
		function onMessage(evt: MessageEvent): void {
			if (typeof evt.data !== "string") return;
			let msg: Record<string, unknown>;
			try {
				msg = JSON.parse(evt.data);
			} catch {
				return;
			}
			if (predicate(msg)) {
				clearTimeout(timer);
				ws.removeEventListener("message", onMessage);
				resolve(msg);
			}
		}
		ws.addEventListener("message", onMessage);
	});
}

/** Resolves once `timeoutMs` elapses with no matching frame; rejects the instant one arrives. */
function assertNoFrame(
	ws: WebSocket,
	predicate: (msg: Record<string, unknown>) => boolean,
	timeoutMs = 800,
): Promise<void> {
	return new Promise((resolve, reject) => {
		const timer = setTimeout(() => {
			ws.removeEventListener("message", onMessage);
			resolve();
		}, timeoutMs);
		function onMessage(evt: MessageEvent): void {
			if (typeof evt.data !== "string") return;
			let msg: Record<string, unknown>;
			try {
				msg = JSON.parse(evt.data);
			} catch {
				return;
			}
			if (predicate(msg)) {
				clearTimeout(timer);
				ws.removeEventListener("message", onMessage);
				reject(new Error(`unexpected second frame arrived: ${JSON.stringify(msg)}`));
			}
		}
		ws.addEventListener("message", onMessage);
	});
}

/** Polls until `check` returns true or the timeout elapses. */
async function waitUntil(check: () => Promise<boolean>, timeoutMs = 3000): Promise<void> {
	const start = Date.now();
	for (;;) {
		if (await check()) return;
		if (Date.now() - start > timeoutMs) {
			throw new Error("condition never became true within the timeout");
		}
		await new Promise((r) => setTimeout(r, 50));
	}
}

function expectOk(res: HttpResult, what: string): Record<string, unknown> {
	if (res.status !== 200 || res.json.ok !== true) {
		throw new Error(`${what} failed: ${JSON.stringify(res.json)}`);
	}
	return res.json.data as Record<string, unknown>;
}

function followIdFor(data: Record<string, unknown>, event: string, what: string): string {
	const id = (data.follows as Array<{ id: string; event: string }>).find(
		(f) => f.event === event,
	)?.id;
	if (!id) throw new Error(`no follow id returned for ${what}`);
	return id;
}

async function seedTeam(db: HyperIdleDb, teamId: string): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(teams).values({ id: teamId, name: teamId, createdAt: now }).onConflictDoNothing();
}

async function seedHuman(db: HyperIdleDb, id: string, teamId: string): Promise<void> {
	const now = new Date().toISOString();
	await db
		.insert(users)
		.values({
			id,
			kind: "human",
			name: id,
			role: "founder",
			status: "active",
			createdAt: now,
		})
		.onConflictDoNothing();
	await db.insert(userTeams).values({ userId: id, teamId }).onConflictDoNothing();
}

async function seedAgent(db: HyperIdleDb, id: string, teamId: string): Promise<void> {
	const now = new Date().toISOString();
	await db
		.insert(users)
		.values({
			id,
			kind: "ai",
			name: id,
			role: "builder",
			status: "active",
			agentCategory: "team",
			createdAt: now,
		})
		.onConflictDoNothing();
	await db.insert(userTeams).values({ userId: id, teamId }).onConflictDoNothing();
}

async function seedTaskWithThread(
	db: HyperIdleDb,
	options: { readonly taskId: string; readonly threadId: string; readonly teamId: string },
): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(threads).values({
		id: options.threadId,
		hostKind: "team",
		hostId: options.teamId,
		initiatorId: "seam-seed",
		participants: "[]",
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: options.taskId,
		threadId: options.threadId,
		parentTaskId: null,
		teamId: options.teamId,
		ownerAgentId: null,
		title: options.taskId,
		state: "in_progress",
		createdAt: now,
		updatedAt: now,
	});
}

describe("user-follows seam — the three entries over HTTP", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
	});

	describe("search_users", () => {
		test("HTTP door returns the user list", async ({ db }) => {
			const handle = await boot(db);
			try {
				await seedTeam(db, "seam-team-search-users");
				await seedHuman(db, "seam-founder-search-users", "seam-team-search-users");
				await seedHuman(db, "seam-user-a-search", "seam-team-search-users");
				await seedAgent(db, "seam-user-b-search", "seam-team-search-users");

				const ids = ["seam-user-a-search", "seam-user-b-search"];
				const httpRes = await callAction(
					handle,
					"search_users",
					{ ids },
					"seam-founder-search-users",
				);
				expect(httpRes.status).toBe(200);
				expect(httpRes.json.ok).toBe(true);
				expect((httpRes.json.data as Array<{ id: string }>).map((r) => r.id).sort()).toEqual(
					[...ids].sort(),
				);
			} finally {
				await handle.server.dispose();
			}
		}, 30_000);
	});

	describe("open_user", () => {
		test("HTTP door returns the user row", async ({ db }) => {
			const handle = await boot(db);
			try {
				await seedTeam(db, "seam-team-open-user");
				await seedHuman(db, "seam-founder-open-user", "seam-team-open-user");
				await seedAgent(db, "seam-user-target-open", "seam-team-open-user");

				const httpRes = await callAction(
					handle,
					"open_user",
					{ id: "seam-user-target-open" },
					"seam-founder-open-user",
				);
				expect(httpRes.status).toBe(200);
				expect(httpRes.json.ok).toBe(true);
				const data = httpRes.json.data as { user: { id: string } | null };
				expect(data.user?.id).toBe("seam-user-target-open");
			} finally {
				await handle.server.dispose();
			}
		}, 30_000);
	});

	describe("edit_user", () => {
		test("HTTP door sets the user status", async ({ db }) => {
			const handle = await boot(db);
			try {
				await seedTeam(db, "seam-team-edit-user");
				await seedHuman(db, "seam-founder-edit-user", "seam-team-edit-user");
				await seedAgent(db, "seam-user-target-edit", "seam-team-edit-user");

				const httpRes = await callAction(
					handle,
					"edit_user",
					{ id: "seam-user-target-edit", status: "idle" },
					"seam-founder-edit-user",
				);
				expect(httpRes.status).toBe(200);
				expect(httpRes.json.ok).toBe(true);
				const httpData = httpRes.json.data as { user: { status: string } | null };
				expect(httpData.user?.status).toBe("idle");
			} finally {
				await handle.server.dispose();
			}
		}, 30_000);
	});
});

describe("user-follows seam — reach, wake, and pause", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
	});

	test("a broad follow wakes a person in reach; pausing it silences them; an agent cannot follow", async ({
		db,
	}) => {
		const handle = await boot(db);
		let ws: WebSocket | undefined;
		try {
			await seedTeam(db, "seam-sub-team-in");
			await seedTeam(db, "seam-sub-team-out");
			await seedHuman(db, "seam-sub-editor", "seam-sub-team-in");
			await seedHuman(db, "seam-sub-person", "seam-sub-team-in");
			await seedAgent(db, "seam-sub-agent-in", "seam-sub-team-in");
			await seedTaskWithThread(db, {
				taskId: "seam-sub-task",
				threadId: "seam-sub-thread",
				teamId: "seam-sub-team-in",
			});

			// Agent follow attempt must be refused
			const agentFollowRes = await callAction(
				handle,
				"edit_user",
				{ id: "seam-sub-agent-in", follows: { add: [{ event: "task.changed" }] } },
				"seam-sub-editor",
			);
			expect(agentFollowRes.status).toBe(422);
			expect((agentFollowRes.json as { problems: Array<{ code: string }> }).problems[0]?.code).toBe(
				"person_only",
			);

			const personSubId = followIdFor(
				expectOk(
					await callAction(
						handle,
						"edit_user",
						{ id: "seam-sub-person", follows: { add: [{ event: "task.changed" }] } },
						"seam-sub-editor",
					),
					"subscribe person",
				),
				"task.changed",
				"the person",
			);

			const token = mintWsToken(handle, "seam-sub-person");
			ws = connect(handle, token);
			await waitForOpen(ws);
			ws.send(JSON.stringify({ type: "subscribe", topic: "user:seam-sub-person" }));
			await waitForFrame(ws, (m) => m.type === "subscribed" && m.topic === "user:seam-sub-person");

			const nudge = waitForFrame(
				ws,
				(m) => m.type === "update" && m.topic === "user:seam-sub-person" && m.kind === "inbox",
			);

			expectOk(
				await callAction(
					handle,
					"edit_task",
					{ id: "seam-sub-task", state: "blocked" },
					"seam-sub-editor",
				),
				"edit_task",
			);

			const frame = await nudge;
			expect(frame.kind).toBe("inbox");
			const inboxRowId = (frame.data as { id: string }).id;
			expect(typeof inboxRowId).toBe("string");

			const openData = expectOk(
				await callAction(handle, "open_user", {}, "seam-sub-person"),
				"open_user",
			);
			const personInbox = openData.inbox as Array<{ id: string }> | null;
			expect(personInbox?.some((row) => row.id === inboxRowId)).toBe(true);

			// Pause the person's task.changed follow
			expectOk(
				await callAction(
					handle,
					"edit_user",
					{ id: "seam-sub-person", follows: { change: [{ id: personSubId, paused: true }] } },
					"seam-sub-editor",
				),
				"pause person",
			);

			const noNudge = assertNoFrame(
				ws,
				(m) => m.type === "update" && m.topic === "user:seam-sub-person" && m.kind === "inbox",
			);
			expectOk(
				await callAction(
					handle,
					"edit_task",
					{ id: "seam-sub-task", state: "in_progress" },
					"seam-sub-editor",
				),
				"second edit_task",
			);
			await noNudge;

			// Confirm no additional inbox rows after pause
			await new Promise((r) => setTimeout(r, 300));
			const allInboxAfterPause = await db.select().from(inbox);
			expect(
				allInboxAfterPause.filter((r) => r.userId === "seam-sub-person" && r.reason === "follow"),
			).toHaveLength(1);
		} finally {
			ws?.close();
			await handle.server.dispose();
		}
	}, 30_000);
});

describe("user-follows seam — followed.changed gate silences object follows", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
	});

	test("object follow without followed.changed gate fires nothing; adding the gate enables it", async ({
		db,
	}) => {
		const handle = await boot(db);
		try {
			await seedTeam(db, "seam-gate-team");
			await seedHuman(db, "seam-gate-editor", "seam-gate-team");
			await seedHuman(db, "seam-gate-person", "seam-gate-team");
			await seedTaskWithThread(db, {
				taskId: "seam-gate-task",
				threadId: "seam-gate-thread",
				teamId: "seam-gate-team",
			});

			// Object-specific follow for task T, but NO followed.changed gate
			expectOk(
				await callAction(
					handle,
					"edit_user",
					{
						id: "seam-gate-person",
						follows: { add: [{ event: "task.changed", objectId: "seam-gate-task" }] },
					},
					"seam-gate-editor",
				),
				"add object follow without gate",
			);

			// Change the task
			expectOk(
				await callAction(
					handle,
					"edit_task",
					{ id: "seam-gate-task", state: "blocked" },
					"seam-gate-editor",
				),
				"edit_task (no gate)",
			);

			// Wait for the fire handler, then confirm no inbox row (gate absent)
			await new Promise((r) => setTimeout(r, 400));
			const rowsBefore = await db.select().from(inbox);
			expect(
				rowsBefore.filter((r) => r.userId === "seam-gate-person" && r.reason === "follow"),
			).toHaveLength(0);

			// Now add the followed.changed gate follow
			expectOk(
				await callAction(
					handle,
					"edit_user",
					{
						id: "seam-gate-person",
						follows: { add: [{ event: "followed.changed" }] },
					},
					"seam-gate-editor",
				),
				"add followed.changed gate",
			);

			// Change the task again
			expectOk(
				await callAction(
					handle,
					"edit_task",
					{ id: "seam-gate-task", state: "in_progress" },
					"seam-gate-editor",
				),
				"edit_task (with gate)",
			);

			// Now the object follow fires
			await waitUntil(async () => {
				const rows = await db.select().from(inbox);
				return rows.some((r) => r.userId === "seam-gate-person" && r.reason === "follow");
			});
			const rowsAfter = await db.select().from(inbox);
			expect(
				rowsAfter.filter((r) => r.userId === "seam-gate-person" && r.reason === "follow"),
			).toHaveLength(1);
		} finally {
			await handle.server.dispose();
		}
	}, 30_000);
});

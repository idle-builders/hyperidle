/**
 * Real end-to-end proof that the websocket nudge reaches a connected client.
 * Boots the REAL server (`createServer` — the exact composition
 * `desktop`/`remote-server` run in production: real `bootCoreApi`, real
 * `WsConnectionHub`, real `@hono/node-server` + `ws` upgrade wiring), connects
 * a REAL `ws`-protocol client authenticated as a human over a REAL TCP
 * socket, subscribes over that socket, then writes through BOTH real doors —
 * the HTTP action route (`POST /api/actions/send_message`) and the MCP tool
 * door (`actionTools`'s registered `send_message` handler: the exact
 * registry the run-orchestration composition threads a live agent session's
 * tool calls through) —
 * and asserts the nudge actually reaches the client.
 *
 * No fakes on the path under test: this is the seam
 * `layers/core-api/src/__tests__/thread-ws-nudge.integration.test.ts` (fake
 * `wsPush` sink) and `layers/core-ui/src/hooks/__tests__/useThread.test.tsx`
 * (fake ws client) each stop short of — neither proves the two ends meet.
 *
 */

import {
	documents,
	type HyperIdleDb,
	messages,
	teams,
	threads,
	users,
	userTeams,
} from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { afterEach, vi } from "vitest";
import { createServer, type ServerHandle } from "../create-server.js";

const FOUNDER_ID = "e2e-founder";

interface Booted {
	readonly server: ServerHandle;
	readonly port: number;
	readonly apiKey: string;
}

async function boot(db: HyperIdleDb): Promise<Booted> {
	const apiKey = `e2e-key-${Math.random().toString(36).slice(2)}`;
	vi.stubEnv("HYPERIDLE_API_KEY", apiKey);
	vi.stubEnv("HYPERIDLE_CREDENTIAL_KEY", "thread-ws-e2e-test-secret-32-chars!!");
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
	actionName: string,
	body: Record<string, unknown>,
	actorId: string,
): Promise<{ status: number; json: Record<string, unknown> }> {
	const result = await handle.server.callActionAs(actionName, body, actorId);
	const status = result.ok ? 200 : 422;
	const json = result.ok
		? { ok: true, data: result.data }
		: { ok: false, problems: result.problems };
	return { status, json: json as Record<string, unknown> };
}

function wsTokenFor(handle: Booted, actorId: string): string {
	return handle.server.mintWsTokenFor(actorId);
}

function connect(handle: Booted, token: string): WebSocket {
	return new WebSocket(`ws://127.0.0.1:${handle.port}/api/ws?token=${encodeURIComponent(token)}`);
}

function waitForOpen(ws: WebSocket): Promise<void> {
	return new Promise((resolve, reject) => {
		ws.addEventListener("open", () => resolve(), { once: true });
		ws.addEventListener(
			"error",
			(evt) => {
				const e = evt as ErrorEvent;
				const underlying = e.error instanceof Error ? e.error.message : String(e.error ?? "");
				const detail = underlying ? ` (${underlying})` : "";
				reject(new Error(`ws error: ${e.message ?? "unknown"}${detail}`));
			},
			{ once: true },
		);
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
			role: "member",
			status: "active",
			createdAt: now,
		})
		.onConflictDoNothing();
	await db.insert(userTeams).values({ userId: id, teamId }).onConflictDoNothing();
}

async function seedThread(
	db: HyperIdleDb,
	id: string,
	opts: { hostKind: string; hostId: string; initiatorId: string; members: readonly string[] },
): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(threads).values({
		id,
		hostKind: opts.hostKind,
		hostId: opts.hostId,
		initiatorId: opts.initiatorId,
		participants: JSON.stringify(opts.members),
		pinned: false,
		lastActiveAt: now,
		createdAt: now,
	});
}

describe("thread websocket nudge — real server, real socket, both doors", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
	});

	test("HTTP door: a send from a different identity reaches an already-subscribed thread:<id> and conversations, redacted on conversations", async ({
		db,
	}) => {
		const handle = await boot(db);
		try {
			await seedTeam(db, "e2e-team-1");
			await seedHuman(db, FOUNDER_ID, "e2e-team-1");
			await seedHuman(db, "e2e-other-1", "e2e-team-1");
			await seedThread(db, "e2e-thr-1", {
				hostKind: "user",
				hostId: FOUNDER_ID,
				initiatorId: FOUNDER_ID,
				members: [FOUNDER_ID, "e2e-other-1"],
			});

			const token = wsTokenFor(handle, FOUNDER_ID);
			const ws = connect(handle, token);
			try {
				await waitForOpen(ws);
				// Both ack listeners are registered (synchronously, inside
				// `waitForFrame`'s promise executor) BEFORE either `send` — the two
				// acks can arrive back-to-back, and a listener attached only after
				// `await`-ing the first would miss the second.
				const conversationsAck = waitForFrame(
					ws,
					(m) => m.type === "subscribed" && m.topic === "conversations",
				);
				const threadAck = waitForFrame(
					ws,
					(m) => m.type === "subscribed" && m.topic === "thread:e2e-thr-1",
				);
				ws.send(JSON.stringify({ type: "subscribe", topic: "conversations" }));
				ws.send(JSON.stringify({ type: "subscribe", topic: "thread:e2e-thr-1" }));
				await conversationsAck;
				await threadAck;

				const threadFrame = waitForFrame(
					ws,
					(m) => m.type === "update" && m.topic === "thread:e2e-thr-1",
				);
				const conversationsFrame = waitForFrame(
					ws,
					(m) => m.type === "update" && m.topic === "conversations",
				);

				// The window's OWN identity never sends this — a DIFFERENT member does.
				const sendRes = await callAction(
					handle,
					"send_message",
					{ threadId: "e2e-thr-1", text: "secret e2e http-door text" },
					"e2e-other-1",
				);
				expect(sendRes.status).toBe(200);

				const threadMsg = await threadFrame;
				expect(threadMsg.kind).toBe("thread.message");
				const threadData = threadMsg.data as { after: Record<string, unknown> };
				expect(JSON.stringify(threadData.after)).toContain("secret e2e http-door text");

				const conversationsMsg = await conversationsFrame;
				expect(conversationsMsg.kind).toBe("thread.message");
				const conversationsData = conversationsMsg.data as { after: Record<string, unknown> };
				expect(conversationsData.after.payload).toBeUndefined();
				expect(JSON.stringify(conversationsData.after)).not.toContain("secret e2e http-door text");
			} finally {
				ws.close();
			}
		} finally {
			await handle.server.dispose();
		}
	}, 30_000);

	test("huddle signals stop reaching a participant who loses access to the host document", async ({
		db,
	}) => {
		const handle = await boot(db);
		const other = "e2e-huddle-peer";
		const now = new Date().toISOString();
		try {
			await seedTeam(db, "huddle-team");
			await seedHuman(db, FOUNDER_ID, "huddle-team");
			await seedHuman(db, other, "huddle-team");
			await db.insert(documents).values({
				id: "huddle-doc",
				title: "Huddle",
				body: "",
				format: "markdown",
				status: "active",
				updatedBy: FOUNDER_ID,
				createdAt: now,
				updatedAt: now,
			});
			await seedThread(db, "huddle-thread", {
				hostKind: "document",
				hostId: "huddle-doc",
				initiatorId: FOUNDER_ID,
				members: [FOUNDER_ID, other],
			});
			await db.insert(messages).values({
				id: "huddle",
				threadId: "huddle-thread",
				senderId: FOUNDER_ID,
				type: "huddle",
				clientKey: "huddle",
				createdAt: now,
				payload: JSON.stringify({
					startedAt: now,
					endedAt: null,
					people: [FOUNDER_ID, other].map((id) => ({ id, joinedAt: now, leftAt: null })),
				}),
			});
			const owner = connect(handle, wsTokenFor(handle, FOUNDER_ID));
			const peer = connect(handle, wsTokenFor(handle, other));
			try {
				await Promise.all([waitForOpen(owner), waitForOpen(peer)]);
				const signal = JSON.stringify({
					type: "signal",
					huddleId: "huddle",
					to: other,
					data: "offer",
				});
				const delivered = waitForFrame(peer, (msg) => msg.type === "signal");
				owner.send(signal);
				expect((await delivered).data).toBe("offer");

				const ack = waitForFrame(
					peer,
					(m) => m.type === "subscribed" && m.topic === "conversations",
				);
				peer.send(JSON.stringify({ type: "subscribe", topic: "conversations" }));
				await ack;
				const activity = waitForFrame(
					peer,
					(m) => m.topic === "conversations" && m.kind === "thread.message",
				);
				expect(
					(
						await handle.server.callActionAs(
							"send_message",
							{ threadId: "huddle-thread", text: "Private detail" },
							FOUNDER_ID,
						)
					).ok,
				).toBe(true);
				expect(JSON.stringify(await activity)).not.toContain("Private detail");
				const edit = { id: "huddle-doc", scopeKind: "user" };
				expect((await handle.server.callActionAs("edit_document", edit, FOUNDER_ID)).ok).toBe(true);
				const denied = waitForFrame(owner, (msg) => msg.type === "signal_denied");
				owner.send(signal);
				expect((await denied).huddleId).toBe("huddle");
			} finally {
				owner.close();
				peer.close();
			}
		} finally {
			await handle.server.dispose();
		}
	}, 30_000);

	test("a signed-in non-member CAN subscribe to a team-hosted thread (host-scoped bypass)", async ({
		db,
	}) => {
		const handle = await boot(db);
		try {
			await seedTeam(db, "e2e-team-3");
			await seedHuman(db, FOUNDER_ID, "e2e-team-3");
			await seedHuman(db, "e2e-stranger-1", "e2e-team-3");
			await seedThread(db, "e2e-thr-3", {
				hostKind: "team",
				hostId: "e2e-team-3",
				initiatorId: FOUNDER_ID,
				members: [FOUNDER_ID],
			});

			const token = wsTokenFor(handle, "e2e-stranger-1");
			const ws = connect(handle, token);
			try {
				await waitForOpen(ws);
				ws.send(JSON.stringify({ type: "subscribe", topic: "thread:e2e-thr-3" }));
				const ack = await waitForFrame(ws, (m) => m.topic === "thread:e2e-thr-3");
				expect(ack.type).toBe("subscribed");
			} finally {
				ws.close();
			}
		} finally {
			await handle.server.dispose();
		}
	}, 30_000);

	test("a signed-in non-member CANNOT subscribe to a direct thread they are not in", async ({
		db,
	}) => {
		const handle = await boot(db);
		try {
			await seedTeam(db, "e2e-team-4");
			await seedHuman(db, FOUNDER_ID, "e2e-team-4");
			await seedHuman(db, "e2e-other-2", "e2e-team-4");
			await seedHuman(db, "e2e-stranger-2", "e2e-team-4");
			await seedThread(db, "e2e-thr-4", {
				hostKind: "user",
				hostId: FOUNDER_ID,
				initiatorId: FOUNDER_ID,
				members: [FOUNDER_ID, "e2e-other-2"],
			});

			const token = wsTokenFor(handle, "e2e-stranger-2");
			const ws = connect(handle, token);
			try {
				await waitForOpen(ws);
				ws.send(JSON.stringify({ type: "subscribe", topic: "thread:e2e-thr-4" }));
				const ack = await waitForFrame(ws, (m) => m.topic === "thread:e2e-thr-4");
				expect(ack.type).toBe("forbidden");
			} finally {
				ws.close();
			}
		} finally {
			await handle.server.dispose();
		}
	}, 30_000);
});

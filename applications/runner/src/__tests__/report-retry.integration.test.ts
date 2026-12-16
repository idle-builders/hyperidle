/**
 * Report retry: a failed edit_session is persisted and re-delivered once the server recovers,
 * and a pending report from a previous run survives a runner restart.
 */

import * as fs from "node:fs";
import * as http from "node:http";
import type { AddressInfo } from "node:net";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { agentSessions, type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import { createServer } from "@hyperidle/remote-server/create-server";
import {
	agentRunnerKeys,
	applyRunnerMigrations,
	createPgliteRunnerDb,
	pendingSessionReports,
} from "@hyperidle/runner-db";
import { giveUserKey } from "@hyperidle/user";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { resolveFreePort, startRunner } from "../index.js";
import { makeCorePgDb, makeScriptedBoot } from "./agent-runner-test-support.js";

// ---- Constants ----

const TEAM = "report-retry-team";
const PERSON = "report-retry-person";
const PERSON_KEY = "report-retry-person-key";
const AGENT = "report-retry-agent";
const AGENT_KEY = "report-retry-agent-key";
const SERVER_KEY = "report-retry-server-key";

const RUNNER_MIGRATIONS_FOLDER = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../../../../framework/runner-db/drizzle",
);

// ---- Helpers ----

async function seedPeople(db: HyperIdleDb): Promise<void> {
	const at = new Date(Date.now() - 60_000).toISOString();
	await db.insert(teams).values({ id: TEAM, name: "Retry", createdAt: at });
	await db.insert(users).values([
		{ id: PERSON, kind: "human", name: "Person", role: "founder", status: "active", createdAt: at },
		{
			id: AGENT,
			kind: "ai",
			name: "Agent",
			role: "builder",
			status: "active",
			ownerUserId: PERSON,
			createdAt: at,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: PERSON, teamId: TEAM },
		{ userId: AGENT, teamId: TEAM },
	]);
	await giveUserKey(db, PERSON, PERSON_KEY);
	// @lore: no agent key — runner only takes agents where hasKey is false; tests needing a known key seed it themselves.
}

async function bootTestServer(db: HyperIdleDb): Promise<{ url: string; dispose(): Promise<void> }> {
	vi.stubEnv("HYPERIDLE_API_KEY", SERVER_KEY);
	const handle = await createServer(0, { db });
	const address = handle.httpServer.address();
	if (!address || typeof address === "string") throw new Error("server did not bind TCP");
	const url = `http://127.0.0.1:${(address as AddressInfo).port}`;
	return {
		url,
		async dispose() {
			await handle.dispose();
		},
	};
}

async function waitFor<T>(
	what: string,
	probe: () => Promise<T | false | undefined | null>,
	timeoutMs = 12_000,
): Promise<T> {
	const deadline = Date.now() + timeoutMs;
	for (;;) {
		const v = await probe();
		if (v) return v;
		if (Date.now() > deadline) throw new Error(`timed out waiting for: ${what}`);
		await new Promise((r) => setTimeout(r, 50));
	}
}

// ---- Proxy ----

interface TestProxy {
	readonly url: string;
	setBlockEditSession(block: boolean): void;
	close(): Promise<void>;
}

/** Minimal HTTP proxy; can block POST /api/actions/edit_session on demand. */
async function startEditSessionProxy(realServerUrl: string): Promise<TestProxy> {
	let blockEditSession = false;

	const server = http.createServer((req, res) => {
		const isEditSession = req.url === "/api/actions/edit_session" && req.method === "POST";

		if (blockEditSession && isEditSession) {
			res.writeHead(503, { "Content-Type": "text/plain" });
			res.end("Service Unavailable");
			return;
		}

		const chunks: Buffer[] = [];
		req.on("data", (chunk) => {
			if (Buffer.isBuffer(chunk)) chunks.push(chunk);
			else if (typeof chunk === "string") chunks.push(Buffer.from(chunk));
		});
		req.on("end", () => {
			const body = chunks.length ? Buffer.concat(chunks) : undefined;

			const headers: Record<string, string> = {};
			const rh = req.rawHeaders;
			for (let i = 0; i + 1 < rh.length; i += 2) {
				const name = rh[i] ?? "";
				const lower = name.toLowerCase();
				if (lower !== "host" && lower !== "content-length" && lower !== "transfer-encoding") {
					headers[name] = rh[i + 1] ?? "";
				}
			}

			fetch(
				new Request(`${realServerUrl}${req.url ?? "/"}`, {
					method: req.method,
					headers,
					body: body?.length ? body : undefined,
				}),
			)
				.then(async (resp) => {
					const buf = Buffer.from(await resp.arrayBuffer());
					const respHeaders: Record<string, string> = {};
					resp.headers.forEach((v, k) => {
						respHeaders[k] = v;
					});
					res.writeHead(resp.status, respHeaders);
					res.end(buf);
				})
				.catch(() => {
					res.writeHead(502);
					res.end("Bad Gateway");
				});
		});
	});

	// Forward WS upgrades as a TCP tunnel so the runner's inbox subscription works.
	// Only edit_session HTTP calls are blocked; WS nudges must pass through so
	// the scripted run fires within the test's time budget.
	server.on("upgrade", (req, clientSocket, head) => {
		const targetUrl = new URL(realServerUrl);
		const targetPort = Number(targetUrl.port);
		const serverSocket = net.createConnection({ host: "127.0.0.1", port: targetPort }, () => {
			const headerLines = [`GET ${req.url ?? "/"} HTTP/1.1`];
			const rh = req.rawHeaders;
			for (let i = 0; i + 1 < rh.length; i += 2) {
				const name = rh[i] ?? "";
				const val = rh[i + 1] ?? "";
				headerLines.push(
					name.toLowerCase() === "host" ? `Host: 127.0.0.1:${targetPort}` : `${name}: ${val}`,
				);
			}
			headerLines.push("", "");
			serverSocket.write(headerLines.join("\r\n"));
			if (head.length > 0) serverSocket.write(head);
		});
		serverSocket.pipe(clientSocket);
		clientSocket.pipe(serverSocket);
		serverSocket.on("error", () => clientSocket.destroy());
		clientSocket.on("error", () => serverSocket.destroy());
	});

	await new Promise<void>((resolve, reject) => {
		server.once("error", reject);
		server.listen(0, "127.0.0.1", () => resolve());
	});

	const addr = server.address() as AddressInfo;
	return {
		url: `http://127.0.0.1:${addr.port}`,
		setBlockEditSession: (block) => {
			blockEditSession = block;
		},
		close: () =>
			new Promise<void>((resolve, reject) => server.close((e) => (e ? reject(e) : resolve()))),
	};
}

// ---- Setup / teardown ----

let tempDataDir: string;
let tempSpacesDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "report-retry-"));
	tempSpacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "report-retry-spaces-"));
	vi.stubEnv("HYPERIDLE_SPACES_DIR", tempSpacesDir);
});

afterEach(() => {
	vi.unstubAllEnvs();
	try {
		fs.rmSync(tempDataDir, { recursive: true, force: true });
	} catch {
		/* best-effort */
	}
	try {
		fs.rmSync(tempSpacesDir, { recursive: true, force: true });
	} catch {
		/* best-effort */
	}
});

// ---- Tests ----

describe("report retry", () => {
	test("failed report persisted and delivered after server recovers", async () => {
		const dbHandle = await makeCorePgDb(tempDataDir);
		const db = dbHandle.db;
		try {
			await seedPeople(db);

			const server = await bootTestServer(db);
			const proxy = await startEditSessionProxy(server.url);
			try {
				const runs: string[] = [];
				const runner = await startRunner({
					serverUrl: proxy.url,
					personKey: PERSON_KEY,
					dataDir: tempDataDir,
					agentExecution: makeScriptedBoot(async (run) => {
						await run.call("send_message", { text: "pong" });
					}, runs),
					mcpPort: await resolveFreePort(),
					// Fast retry so the test completes in well under its timeout.
					reportRetryIntervalMs: 500,
				});
				try {
					await runner.start();

					// Wait for the runner to hold the agent before we block edit_session.
					await waitFor("runner holds agent", async () =>
						runner.heldAgentIds().includes(AGENT) ? true : undefined,
					);

					// Block edit_session so run reports fail to deliver.
					proxy.setBlockEditSession(true);

					// Send a message to trigger a run while the proxy blocks edit_session.
					// The runner's sweep picks it up because the message is in the inbox now.
					const { createCoreDoor } = await import("@hyperidle/agent-orchestration");
					const door = createCoreDoor(fetch, `${server.url}/api`);
					const sent = await door.call<{ thread: { id: string } }>(PERSON_KEY, "send_message", {
						recipients: [AGENT],
						text: "trigger",
					});
					if (!sent.ok) throw new Error(`send_message failed: ${JSON.stringify(sent.problems)}`);

					// Wait for the scripted run to complete (run pushed to array).
					await waitFor("run completed", async () => (runs.length > 0 ? true : undefined));

					// Give time for reportSession to persist the failed report.
					await new Promise((r) => setTimeout(r, 300));

					// Verify no session on server yet (delivery was blocked).
					const before = await db
						.select()
						.from(agentSessions)
						.where(eq(agentSessions.agentId, AGENT));
					expect(before.filter((r) => r.state === "ended")).toHaveLength(0);

					// Unblock — the retry interval fires within 500ms and delivers.
					proxy.setBlockEditSession(false);

					// Wait for the session to appear on the server.
					const session = await waitFor("session delivered", async () => {
						const rows = await db
							.select()
							.from(agentSessions)
							.where(eq(agentSessions.agentId, AGENT));
						return rows.find((r) => r.state === "ended") ?? undefined;
					});
					expect(session.outcome).toBe("completed");
				} finally {
					await runner.stop();
				}
			} finally {
				await proxy.close();
				await server.dispose();
			}
		} finally {
			await dbHandle.close();
		}
	}, 25_000);

	test("pending report from previous run delivered after restart", async () => {
		const SESSION_ID = "retry-restart-session";

		const dbHandle = await makeCorePgDb(tempDataDir);
		const db = dbHandle.db;
		try {
			await seedPeople(db);
			// Give the agent a known key on the server so edit_session succeeds
			// when the runner replays the seeded pending report with that key.
			await giveUserKey(db, AGENT, AGENT_KEY);

			const server = await bootTestServer(db);
			try {
				// Seed the runner DB with a pending report and the agent's key —
				// simulating a runner that crashed before it could deliver.
				const runnerDbDir = path.join(tempDataDir, "runner-pg");
				await applyRunnerMigrations(runnerDbDir, RUNNER_MIGRATIONS_FOLDER);
				const seedHandle = await createPgliteRunnerDb(runnerDbDir);
				const now = new Date().toISOString();
				await seedHandle.db.insert(agentRunnerKeys).values({
					agentId: AGENT,
					agentKey: AGENT_KEY,
					movedAway: 0,
					createdAt: now,
					updatedAt: now,
				});
				await seedHandle.db.insert(pendingSessionReports).values({
					sessionId: SESSION_ID,
					agentId: AGENT,
					payloadJson: JSON.stringify({ state: "ended", outcome: "completed" }),
					createdAt: now,
					nextRetryAt: now,
					attemptCount: 0,
				});
				await seedHandle.close();

				const runner = await startRunner({
					serverUrl: server.url,
					personKey: PERSON_KEY,
					dataDir: tempDataDir,
					agentExecution: makeScriptedBoot(async () => undefined, []),
					mcpPort: await resolveFreePort(),
				});
				try {
					await runner.start();

					// retryPendingReports() runs immediately on start and delivers the seeded row.
					const session = await waitFor("seeded session delivered", async () => {
						const rows = await db
							.select()
							.from(agentSessions)
							.where(eq(agentSessions.id, SESSION_ID));
						return rows.find((r) => r.state === "ended") ?? undefined;
					});
					expect(session.agentId).toBe(AGENT);
				} finally {
					await runner.stop();
				}
			} finally {
				await server.dispose();
			}
		} finally {
			await dbHandle.close();
		}
	}, 20_000);
});

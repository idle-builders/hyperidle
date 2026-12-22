/** A session report the runner could not deliver before it stopped is delivered when it starts again. */

import { spawn } from "node:child_process";
import { once } from "node:events";
import * as fs from "node:fs";
import { createServer, request } from "node:http";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { persistPendingReport } from "@hyperidle/agent-orchestration";
import {
	agentSessions,
	type HyperIdleDb,
	tasks,
	teams,
	threads,
	users,
	userTeams,
} from "@hyperidle/db";
import {
	agentRunnerKeys,
	agentSessionRequests,
	applyRunnerMigrations,
	createPgliteRunnerDb,
	pendingSessionReports,
	sessions,
} from "@hyperidle/runner-db";
import { giveUserKey } from "@hyperidle/user";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { resolveFreePort, startRunner } from "../index.js";
import {
	deferred,
	makeCorePgDb,
	makeFailingBoot,
	makeRunnerDb,
	startTestServer,
	waitFor,
} from "./agent-runner-test-support.js";

// ---- Constants ----

const TEAM = "report-retry-team";
const PERSON = "report-retry-person";
const PERSON_KEY = "report-retry-person-key";
const AGENT = "report-retry-agent";
const AGENT_KEY = "report-retry-agent-key";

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
	test("pending report from previous run delivered after restart", async () => {
		const SESSION_ID = "retry-restart-session";

		const dbHandle = await makeCorePgDb(tempDataDir);
		const db = dbHandle.db;
		try {
			await seedPeople(db);
			// Give the agent a known key on the server so edit_session succeeds
			// when the runner replays the seeded pending report with that key.
			await giveUserKey(db, AGENT, AGENT_KEY);

			const server = await startTestServer(db);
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
					agentExecution: makeFailingBoot(),
					mcpPort: await resolveFreePort(),
				});
				try {
					await runner.start();

					// Report delivery runs immediately on start and delivers the seeded row.
					const session = await waitFor("seeded session delivered", async () => {
						const rows = await db
							.select()
							.from(agentSessions)
							.where(eq(agentSessions.id, SESSION_ID));
						return rows.find((r) => r.state === "ended") ?? undefined;
					});
					expect(session.agentId).toBe(AGENT);

					const order: string[] = [];
					const first = runner.stop().then(() => order.push("first"));
					const second = runner.stop().then(() => order.push("second"));
					await Promise.all([first, second]);
					expect(order).toEqual(["first", "second"]);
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

test.each([
	{ mode: "queued retry", reserved: false, stopDuringRetry: false, expectedUnrelated: "failed" },
	{ mode: "reserved session", reserved: true, stopDuringRetry: false, expectedUnrelated: "failed" },
	{
		mode: "stop during retry",
		reserved: false,
		stopDuringRetry: true,
		expectedUnrelated: "pending",
	},
])(
	"startup retries a held report before dispatch ($mode)",
	async ({ reserved, stopDuringRetry, expectedUnrelated }) => {
		const core = await makeCorePgDb(tempDataDir);
		const local = await makeRunnerDb();
		const now = new Date().toISOString();
		const sessionId = "undelivered-session";
		const parked = "parked-retry";
		const unrelated = "unrelated-request";
		try {
			await seedPeople(core.db);
			await giveUserKey(core.db, AGENT, AGENT_KEY);
			await local.db.insert(agentRunnerKeys).values({
				agentId: AGENT,
				agentKey: AGENT_KEY,
				movedAway: 0,
				createdAt: now,
				updatedAt: now,
			});
			await persistPendingReport(local.db, sessionId, AGENT, '{"state":"running"}');
			await local.db.insert(agentSessionRequests).values(
				[parked, unrelated].map((id) => ({
					id,
					sourceKind: "assistant" as const,
					sourceId: id,
					streamId: `thread:${id}`,
					agentId: AGENT,
					userId: PERSON,
					promptMode: "conversation" as const,
					sourceCorrelationJson: JSON.stringify({
						threadId: id,
						messageId: id,
						userId: PERSON,
						agentId: AGENT,
					}),
					idempotencyKey: id,
					status: "pending" as const,
					serverSessionId: id === parked && !reserved ? sessionId : null,
					createdAt: now,
					updatedAt: now,
				})),
			);
			if (reserved) {
				await local.db.insert(sessions).values({
					id: sessionId,
					agentId: AGENT,
					requestId: parked,
					modelTier: "fast",
					startedAt: now,
					state: "active",
				});
			}
			const server = await startTestServer(core.db);
			const retryEntered = deferred<void>();
			const retryRelease = deferred<void>();
			const originalFetch = globalThis.fetch;
			const traffic: string[] = [];
			vi.stubGlobal("fetch", async (...args: Parameters<typeof fetch>) => {
				const [request] = args;
				if (request instanceof Request && request.url.startsWith(server.url)) {
					const action = new URL(request.url).pathname;
					traffic.push(action);
					if (action.endsWith("/edit_session")) {
						const body = (await request.clone().json()) as { id: string };
						if (body.id === sessionId) {
							retryEntered.resolve();
							if (stopDuringRetry) await retryRelease.promise;
							return new Response(null, { status: 503 });
						}
					}
				}
				return originalFetch(...args);
			});
			try {
				const runner = await startRunner({
					serverUrl: server.url,
					personKey: PERSON_KEY,
					dataDir: tempDataDir,
					agentExecution: makeFailingBoot(),
					mcpPort: await resolveFreePort(),
					_runnerDb: local.db,
				});
				try {
					const starting = runner.start();
					if (stopDuringRetry) {
						await Promise.race([retryEntered.promise, starting]);
						const stopping = runner.stop();
						retryRelease.resolve();
						await stopping;
					}
					await starting;
					expect(traffic[0]).toBe("/api/actions/edit_session");
					expect(traffic.includes("/api/actions/open_user")).toBe(!stopDuringRetry);
					const [request] = await local.db
						.select()
						.from(agentSessionRequests)
						.where(eq(agentSessionRequests.id, parked));
					expect(request?.status).toBe("pending");
					expect(request?.claimToken).toBeNull();
					const [other] = await local.db
						.select()
						.from(agentSessionRequests)
						.where(eq(agentSessionRequests.id, unrelated));
					expect(other?.status).toBe(expectedUnrelated);
					const [report] = await local.db
						.select()
						.from(pendingSessionReports)
						.where(eq(pendingSessionReports.sessionId, sessionId));
					expect(report?.attemptCount).toBe(1);
				} finally {
					await runner.stop();
				}
			} finally {
				vi.unstubAllGlobals();
				await server.dispose();
			}
		} finally {
			await local.release();
			await core.close();
		}
	},
	20_000,
);

// Forward the real runner's HTTP and WebSocket traffic, withholding the first report's
// acknowledgement so the process can die after the commit but before dequeue.
async function holdFirstAck(url: string) {
	const deliveries: { reportId: string; status: number }[] = [];
	const proxy = createServer((req, res) => {
		const report = req.url === "/api/actions/edit_session";
		const chunks: Buffer[] = [];
		if (report) req.on("data", (chunk) => chunks.push(chunk));
		const target = request(
			url + req.url,
			{ method: req.method, headers: req.headers },
			(upstream) => {
				if (report) {
					deliveries.push({
						reportId: JSON.parse(Buffer.concat(chunks).toString()).reportId,
						status: upstream.statusCode ?? 0,
					});
					if (deliveries.length === 1) {
						upstream.resume();
						return;
					}
				}
				upstream.on("error", () => res.destroy());
				res.writeHead(upstream.statusCode ?? 502, upstream.headers);
				upstream.pipe(res);
			},
		);
		req.on("error", () => target.destroy());
		target.on("error", () => res.destroy());
		req.pipe(target);
	});
	proxy.on("upgrade", (req, socket, head) => {
		const target = request(url + req.url, { headers: req.headers });
		const onPreUpgradeError = () => target.destroy();
		socket.on("error", onPreUpgradeError);
		target.on("error", () => socket.destroy());
		target.on("upgrade", (reply, peer, rest) => {
			socket.off("error", onPreUpgradeError);
			peer.on("error", () => socket.destroy());
			socket.on("error", () => peer.destroy());
			socket.write(
				[
					"HTTP/1.1 101 Switching Protocols",
					...Object.entries(reply.headers).map(([k, v]) => `${k}: ${v}`),
					"",
					"",
				].join("\r\n"),
			);
			socket.write(rest);
			peer.write(head);
			socket.pipe(peer).pipe(socket);
		});
		target.end();
	});
	proxy.listen(0, "127.0.0.1");
	await once(proxy, "listening");
	const address = proxy.address();
	if (!address || typeof address === "string") throw Error("missing proxy port");
	return { proxy, deliveries, url: `http://127.0.0.1:${address.port}` };
}

async function sendAndStop(
	url: string,
	deliveries: readonly { reportId: string; status: number }[],
	signal: "SIGKILL" | "SIGTERM",
) {
	const child = spawn(
		process.execPath,
		["--import", "tsx", fileURLToPath(new URL("../runner-entry.ts", import.meta.url))],
		{
			env: {
				HOME: tempDataDir,
				PATH: process.env.PATH,
				HYPERIDLE_SERVER_URL: url,
				HYPERIDLE_API_KEY: PERSON_KEY,
				HYPERIDLE_DATA_DIR: tempDataDir,
				HYPERIDLE_SPACES_DIR: tempSpacesDir,
			},
			stdio: ["ignore", "pipe", "inherit"],
		},
	);
	// Standalone signal handlers are installed only after startup drains the retry queue.
	let output = "";
	child.stdout.on("data", (chunk) => {
		output += chunk;
	});
	const exited = once(child, "exit");
	const stopped = () => child.exitCode !== null || child.signalCode !== null;
	try {
		await waitFor(
			"committed report",
			async () => {
				if (stopped()) throw Error("runner exited before sending report");
				return signal === "SIGKILL"
					? deliveries.length === 1
					: deliveries.length === 2 && output.includes("runner started");
			},
			25000,
		);
		child.kill(signal);
		await waitFor("runner exit", async () => stopped());
		expect(await exited).toEqual(signal === "SIGKILL" ? [null, "SIGKILL"] : [0, null]);
	} finally {
		if (!stopped()) child.kill("SIGKILL");
		await exited;
	}
}

test("SIGKILL after the server commits replays the same report and charges the task once", async () => {
	const sessionId = "kill-session",
		taskId = "kill-task",
		threadId = "kill-thread";
	const now = new Date().toISOString();
	const dir = path.join(tempDataDir, "runner-pg");
	await applyRunnerMigrations(dir, RUNNER_MIGRATIONS_FOLDER);
	const local = await createPgliteRunnerDb(dir);
	let reportId: string;

	try {
		await local.db.insert(agentRunnerKeys).values({
			agentId: AGENT,
			agentKey: AGENT_KEY,
			movedAway: 0,
			createdAt: now,
			updatedAt: now,
		});
		await persistPendingReport(
			local.db,
			sessionId,
			AGENT,
			JSON.stringify({
				state: "queued",
				taskId,
				threadId,
				tokensJson: JSON.stringify({ input: 17 }),
			}),
		);
		const [report] = await local.db.select().from(pendingSessionReports);
		if (!report) throw Error("report not enqueued");
		reportId = report.reportId;
	} finally {
		await local.close();
	}

	const core = await makeCorePgDb(tempDataDir);
	const db = core.db;
	try {
		await seedPeople(db);
		await giveUserKey(db, AGENT, AGENT_KEY);
		await db.insert(threads).values({
			id: threadId,
			hostKind: "team",
			hostId: TEAM,
			initiatorId: PERSON,
			participants: JSON.stringify([PERSON, AGENT]),
			createdAt: now,
			lastActiveAt: now,
		});
		await db.insert(tasks).values({
			id: taskId,
			teamId: TEAM,
			title: "One charge",
			threadId,
			ownerAgentId: AGENT,
			state: "accepted",
			createdAt: now,
			updatedAt: now,
		});
		const server = await startTestServer(db);
		try {
			const { proxy, deliveries, url } = await holdFirstAck(server.url);
			try {
				const taskTokens = async () => {
					const [task] = await db.select().from(tasks).where(eq(tasks.id, taskId));
					return JSON.parse(task?.tokensActualJson ?? "null");
				};
				await sendAndStop(url, deliveries, "SIGKILL");
				expect(await taskTokens()).toEqual({ input: 17 });
				await sendAndStop(url, deliveries, "SIGTERM");
				expect(await taskTokens()).toEqual({ input: 17 });
				expect(deliveries).toEqual([
					{ reportId, status: 200 },
					{ reportId, status: 200 },
				]);
				const reopened = await createPgliteRunnerDb(dir);
				try {
					expect(await reopened.db.select().from(pendingSessionReports)).toEqual([]);
				} finally {
					await reopened.close();
				}
			} finally {
				proxy.close();
				proxy.closeAllConnections();
			}
		} finally {
			await server.dispose();
		}
	} finally {
		await core.close();
	}
}, 90000);

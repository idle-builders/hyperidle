/**
 * Boot recovery: runner with a stale `running` request in the DB starts cleanly,
 * reports the lost session to the server, and handles new messages.
 *
 * This test fails on 867c5a873: `startRunner` crashes with
 * "Cannot read properties of undefined (reading 'keyFor')" because
 * `recoverRunningRequests` calls `reportSession` before `runner` is initialized.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { createCoreDoor } from "@hyperidle/agent-orchestration";
import { agentSessions, type HyperIdleDb, messages, teams, users, userTeams } from "@hyperidle/db";
import { createServer } from "@hyperidle/remote-server/create-server";
import {
	agentRunnerKeys,
	agentSessionRequests,
	applyRunnerMigrations,
	createPgliteRunnerDb,
	sessions,
} from "@hyperidle/runner-db";
import { giveUserKey } from "@hyperidle/user";
import { and, eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { resolveFreePort, startRunner } from "../index.js";
import { answersPong, makeCorePgDb, makeScriptedBoot } from "./agent-runner-test-support.js";

const TEAM = "boot-recovery-team";
const PERSON = "boot-recovery-person";
const BUILDER = "boot-recovery-agent";
const PERSON_KEY = "boot-recovery-person-key";
const AGENT_KEY = "boot-recovery-agent-key";

const RUNNER_MIGRATIONS_FOLDER = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../../../../framework/runner-db/drizzle",
);

async function seedPeople(db: HyperIdleDb): Promise<void> {
	const at = new Date(Date.now() - 60_000).toISOString();
	await db.insert(teams).values({ id: TEAM, name: "Recovery", createdAt: at });
	await db.insert(users).values([
		{
			id: PERSON,
			kind: "human",
			name: "Person",
			role: "founder",
			status: "active",
			createdAt: at,
		},
		{
			id: BUILDER,
			kind: "ai",
			name: "Builder",
			role: "builder",
			status: "active",
			ownerUserId: PERSON,
			createdAt: at,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: PERSON, teamId: TEAM },
		{ userId: BUILDER, teamId: TEAM },
	]);
	await giveUserKey(db, PERSON, PERSON_KEY);
	// Register the agent's key on the server so the recovery report reaches a valid actor.
	await giveUserKey(db, BUILDER, AGENT_KEY);
}

/** Seed the runner DB with a `running` request + `active` session + persisted key. */
async function seedRunnerDb(runnerDbDir: string): Promise<void> {
	await applyRunnerMigrations(runnerDbDir, RUNNER_MIGRATIONS_FOLDER);
	const handle = await createPgliteRunnerDb(runnerDbDir);
	const db = handle.db;

	const SESSION_ID = "boot-recovery-session";
	const REQUEST_ID = "boot-recovery-request";
	const now = new Date().toISOString();

	await db.insert(agentSessionRequests).values({
		id: REQUEST_ID,
		sourceKind: "assistant",
		sourceId: "thread-boot-recovery",
		streamId: "thread:thread-boot-recovery",
		agentId: BUILDER,
		promptMode: "instruction",
		sourceCorrelationJson: "{}",
		idempotencyKey: "boot-recovery-idempotency",
		status: "running",
		sessionId: SESSION_ID,
		createdAt: now,
		updatedAt: now,
	});

	await db.insert(sessions).values({
		id: SESSION_ID,
		agentId: BUILDER,
		modelTier: "workhorse",
		startedAt: now,
		state: "active",
		requestId: REQUEST_ID,
		sourceKind: "assistant",
		sourceId: "thread-boot-recovery",
	});

	// Persisted key so runner.start() can load it and flush the pending recovery report.
	await db.insert(agentRunnerKeys).values({
		agentId: BUILDER,
		agentKey: AGENT_KEY,
		movedAway: 0,
		createdAt: now,
		updatedAt: now,
	});

	await handle.close();
}

const SERVER_KEY = "boot-recovery-server-key";

async function bootTestServer(db: HyperIdleDb): Promise<{ url: string; dispose(): Promise<void> }> {
	vi.stubEnv("HYPERIDLE_API_KEY", SERVER_KEY);
	const handle = await createServer(0, { db });
	const address = handle.httpServer.address();
	if (!address || typeof address === "string") throw new Error("server did not bind TCP");
	const url = `http://127.0.0.1:${address.port}`;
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
	timeoutMs = 10_000,
): Promise<T> {
	const deadline = Date.now() + timeoutMs;
	for (;;) {
		const v = await probe();
		if (v) return v;
		if (Date.now() > deadline) throw new Error(`timed out waiting for: ${what}`);
		await new Promise((r) => setTimeout(r, 25));
	}
}

let tempDataDir: string;
let tempSpacesDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "boot-recovery-"));
	tempSpacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "boot-recovery-spaces-"));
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

describe("boot recovery", () => {
	test("runner starts with a stale running request; server session is ended; new message starts a run", async () => {
		const dbHandle = await makeCorePgDb(tempDataDir);
		const db = dbHandle.db;
		try {
			await seedPeople(db);

			// Pre-seed a server session in `running` state so we can verify it ends up `ended`.
			const SESSION_ID = "boot-recovery-session";
			await db.insert(agentSessions).values({ id: SESSION_ID, agentId: BUILDER, state: "running" });

			// Pre-seed the runner DB with a matching running request + active session + key.
			const runnerDbDir = path.join(tempDataDir, "runner-pg");
			await seedRunnerDb(runnerDbDir);

			const server = await bootTestServer(db);
			try {
				const runs: string[] = [];
				// startRunner must not throw even though a running request is in the DB.
				const runner = await startRunner({
					serverUrl: server.url,
					personKey: PERSON_KEY,
					dataDir: tempDataDir,
					agentExecution: makeScriptedBoot(answersPong, runs),
					mcpPort: await resolveFreePort(),
				});
				try {
					await runner.start();

					// Recovery report is flushed after start() loads the persisted key.
					// Server session should now be ended/failed.
					const ended = await waitFor("server session ended", async () => {
						const rows = await db
							.select()
							.from(agentSessions)
							.where(eq(agentSessions.id, SESSION_ID));
						const row = rows[0];
						return row?.state === "ended" ? row : undefined;
					});
					expect(ended.outcome).toBe("failed");

					// New message: agent should respond normally.
					const door = createCoreDoor(fetch, `${server.url}/api`);
					const sent = await door.call<{ thread: { id: string } }>(PERSON_KEY, "send_message", {
						recipients: [BUILDER],
						text: "ping after recovery",
					});
					if (!sent.ok) throw new Error(`send_message failed: ${JSON.stringify(sent.problems)}`);
					const threadId = sent.data.thread.id;

					await waitFor("agent pong after recovery", async () => {
						const rows = await db
							.select()
							.from(messages)
							.where(and(eq(messages.senderId, BUILDER), eq(messages.threadId, threadId)));
						const pong = rows.find(
							(m) => (JSON.parse(m.payload) as { text?: unknown }).text === "pong",
						);
						return pong ?? undefined;
					});
				} finally {
					await runner.stop();
				}
			} finally {
				await server.dispose();
			}
		} finally {
			await dbHandle.close();
		}
	}, 25_000);
});

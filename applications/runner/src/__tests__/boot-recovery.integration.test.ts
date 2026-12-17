/** A runner that stopped mid-run starts cleanly and reports the lost session to the server as failed. */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { agentSessions, type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import {
	agentRunnerKeys,
	agentSessionRequests,
	applyRunnerMigrations,
	createPgliteRunnerDb,
	sessions,
} from "@hyperidle/runner-db";
import { giveUserKey } from "@hyperidle/user";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { resolveFreePort, startRunner } from "../index.js";
import {
	makeCorePgDb,
	makeFailingBoot,
	startTestServer,
	waitFor,
} from "./agent-runner-test-support.js";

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
	test("a request left running when the runner stopped is reported to the server as failed", async () => {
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

			const server = await startTestServer(db);
			try {
				// startRunner must not throw even though a running request is in the DB.
				const runner = await startRunner({
					serverUrl: server.url,
					personKey: PERSON_KEY,
					dataDir: tempDataDir,
					agentExecution: makeFailingBoot(),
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

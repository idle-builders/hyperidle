/** A session report the runner could not deliver before it stopped is delivered when it starts again. */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { agentSessions, type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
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
import {
	makeCorePgDb,
	makeFailingBoot,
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

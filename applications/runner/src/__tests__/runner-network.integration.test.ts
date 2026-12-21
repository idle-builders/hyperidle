/** The runner taking and holding the person's agents against a real server over HTTP. */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { HyperIdleDb } from "@hyperidle/db";
import { teams, users, userTeams } from "@hyperidle/db";
import type { RunnerDb } from "@hyperidle/runner-db";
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

// ---- Seed helpers ----

const PERSON_ID = "runner-integration-person";
const PERSON_KEY = "runner-integration-person-key";
const AGENT_ID = "runner-integration-agent";
const TEAM_ID = "runner-integration-team";

async function seedBase(db: HyperIdleDb): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(teams).values({ id: TEAM_ID, name: "Integration", createdAt: now });
	await db.insert(users).values([
		{
			id: PERSON_ID,
			kind: "human",
			name: "Person",
			role: "founder",
			status: "active",
			createdAt: now,
		},
		{
			id: AGENT_ID,
			kind: "ai",
			name: "Agent",
			role: "builder",
			status: "active",
			ownerUserId: PERSON_ID,
			createdAt: now,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: PERSON_ID, teamId: TEAM_ID },
		{ userId: AGENT_ID, teamId: TEAM_ID },
	]);
	await giveUserKey(db, PERSON_ID, PERSON_KEY);
}

// ---- Setup ----

let tempDataDir: string;
let tempSpacesDir: string;
let runnerDbHandle: { db: RunnerDb; release(): void };
beforeEach(async () => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-integration-"));
	// Give each test its own spaces root so runner1 and runner2 don't collide
	// with agent-space dirs created by other provisioner tests in the same
	// worker (integration tests share a worker with isolate:false, and the
	// shared HYPERIDLE_SPACES_DIR gets Agent/ and Agent-{sha1}/ from previous
	// tests, causing collisionFreeDir to throw on runner2's admission).
	tempSpacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-integration-spaces-"));
	vi.stubEnv("HYPERIDLE_SPACES_DIR", tempSpacesDir);
	runnerDbHandle = await makeRunnerDb();
});
afterEach(() => {
	vi.unstubAllEnvs();
	runnerDbHandle?.release();
	try {
		fs.rmSync(tempDataDir, { recursive: true, force: true });
	} catch {
		// best-effort
	}
	try {
		fs.rmSync(tempSpacesDir, { recursive: true, force: true });
	} catch {
		// best-effort
	}
});

// ---- Tests ----

describe("runner network integration", () => {
	test("runner takes the person's agents over real HTTP", async () => {
		const dbHandle = await makeCorePgDb();
		const db = dbHandle.db;
		await seedBase(db);
		const server = await startTestServer(db);
		try {
			const runner = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				_runnerDb: runnerDbHandle.db,
			});
			await runner.start();
			try {
				await waitFor("agent to be taken", async () => {
					return runner.heldAgentIds().includes(AGENT_ID) || undefined;
				});
				expect(runner.movedAwayAgentIds()).not.toContain(AGENT_ID);
			} finally {
				await runner.stop();
			}
		} finally {
			await server.dispose();
			await dbHandle.close();
		}
	}, 15_000);

	test("restart reuses the persisted agent key", async () => {
		const dbHandle = await makeCorePgDb();
		const db = dbHandle.db;
		await seedBase(db);
		const server = await startTestServer(db);
		try {
			// First run: runner takes the agent.
			const runner1 = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				_runnerDb: runnerDbHandle.db,
			});
			await runner1.start();
			await waitFor("agent taken (run 1)", async () => {
				return runner1.heldAgentIds().includes(AGENT_ID) || undefined;
			});
			const keyHashAfterFirstRun = await db
				.select({ keyHash: users.keyHash })
				.from(users)
				.where(eq(users.id, AGENT_ID))
				.then(([row]) => row?.keyHash);
			expect(keyHashAfterFirstRun).toBeTruthy();
			await runner1.stop();

			// Second run: runner reloads the persisted key — no new edit_user call.
			// Uses the same runner DB instance so the persisted key survives the restart.
			const runner2 = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				_runnerDb: runnerDbHandle.db,
			});
			await runner2.start();
			try {
				await waitFor("agent active (run 2)", async () => {
					return runner2.heldAgentIds().includes(AGENT_ID) || undefined;
				});
				const keyHashAfterSecondRun = await db
					.select({ keyHash: users.keyHash })
					.from(users)
					.where(eq(users.id, AGENT_ID))
					.then(([row]) => row?.keyHash);
				// Key hash must be unchanged — no new key was issued.
				expect(keyHashAfterSecondRun).toBe(keyHashAfterFirstRun);
			} finally {
				await runner2.stop();
			}
		} finally {
			await server.dispose();
			await dbHandle.close();
		}
	}, 20_000);

	test("a second runner taking the agent invalidates the first runner's key, which marks the agent moved away", async () => {
		const r2DataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-integration-r2-"));
		// R2 needs its own runner DB — independent runner state.
		const runnerDb2Handle = await makeRunnerDb();
		const dbHandle = await makeCorePgDb();
		const db = dbHandle.db;
		await seedBase(db);
		const server = await startTestServer(db);
		try {
			// R1 takes the agent via the normal sweep.
			const runner1 = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				_runnerDb: runnerDbHandle.db,
			});
			await runner1.start();
			try {
				await waitFor("R1 takes agent", async () => {
					return runner1.heldAgentIds().includes(AGENT_ID) || undefined;
				});

				// R2 "Move here": explicitly takes the agent with an independent runner-db.
				// takeAgent calls edit_user { key: "new" } with the person key — it always
				// issues a new key regardless of hasKey — so R1's key becomes stale.
				const runner2 = await startRunner({
					serverUrl: server.url,
					personKey: PERSON_KEY,
					dataDir: r2DataDir,
					agentExecution: makeFailingBoot(),
					mcpPort: await resolveFreePort(),
					_runnerDb: runnerDb2Handle.db,
				});
				await runner2.start();
				try {
					await runner2.takeAgent(AGENT_ID);
					// R2 immediately holds the agent.
					expect(runner2.heldAgentIds()).toContain(AGENT_ID);
					expect(runner2.movedAwayAgentIds()).not.toContain(AGENT_ID);

					// R1's next inbox pass uses its now-stale key → server returns 401 →
					// DoorError(401) → markMovedAway + dropAgent.
					await waitFor(
						"R1 marks agent moved-away after 401",
						async () => runner1.movedAwayAgentIds().includes(AGENT_ID) || undefined,
						10_000,
					);
					expect(runner1.heldAgentIds()).not.toContain(AGENT_ID);

					// Extra sweep — R1 stays moved-away; only an explicit takeAgent can reclaim.
					await new Promise((r) => setTimeout(r, 400));
					expect(runner1.movedAwayAgentIds()).toContain(AGENT_ID);
					expect(runner1.heldAgentIds()).not.toContain(AGENT_ID);
				} finally {
					await runner2.stop();
					runnerDb2Handle.release();
					fs.rmSync(r2DataDir, { recursive: true, force: true });
				}
			} finally {
				await runner1.stop();
			}
		} finally {
			await server.dispose();
			await dbHandle.close();
		}
	}, 25_000);

	test("an agent that already has a key is held elsewhere and is not taken", async () => {
		const dbHandle = await makeCorePgDb();
		const db = dbHandle.db;
		await seedBase(db);

		// Add a second agent that already has a key (simulates: held by another runner).
		const AGENT2_ID = "runner-integration-agent2-held";
		const now = new Date().toISOString();
		await db.insert(users).values({
			id: AGENT2_ID,
			kind: "ai",
			name: "Held Agent",
			role: "builder",
			status: "active",
			ownerUserId: PERSON_ID,
			createdAt: now,
		});
		await db.insert(userTeams).values({ userId: AGENT2_ID, teamId: TEAM_ID });
		// Give AGENT2 a key — this sets hasKey=true on the UserRow the runner reads.
		await giveUserKey(db, AGENT2_ID, "other-runner-key");

		const server = await startTestServer(db);
		try {
			const runner = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				_runnerDb: runnerDbHandle.db,
			});
			await runner.start();
			try {
				await waitFor("free agent taken", async () => {
					return runner.heldAgentIds().includes(AGENT_ID) || undefined;
				});
				// The free agent was taken; the held agent was not.
				expect(runner.heldAgentIds()).toContain(AGENT_ID);
				expect(runner.heldAgentIds()).not.toContain(AGENT2_ID);
				// Wait one more sweep to confirm AGENT2 stays un-taken.
				await new Promise((r) => setTimeout(r, 400));
				expect(runner.heldAgentIds()).not.toContain(AGENT2_ID);
			} finally {
				await runner.stop();
			}
		} finally {
			await server.dispose();
			await dbHandle.close();
		}
	}, 15_000);

	test("shutdown cancels a version check still in flight", async () => {
		const healthStarted = deferred<AbortSignal | null>();
		const releaseHealth = deferred<void>();
		const fetchStub = vi.spyOn(globalThis, "fetch").mockImplementation(async (_input, init) => {
			const signal = init?.signal ?? null;
			signal?.addEventListener("abort", () => releaseHealth.resolve(), { once: true });
			healthStarted.resolve(signal);
			await releaseHealth.promise;
			return Response.json({ version: "9.9.9" });
		});
		const notices: string[] = [];
		const runner = await startRunner({
			serverUrl: "http://127.0.0.1:1",
			personKey: PERSON_KEY,
			dataDir: tempDataDir,
			agentExecution: makeFailingBoot(),
			mcpPort: await resolveFreePort(),
			clientVersion: "1.0.0",
			notifyDesktop: (text) => notices.push(text),
			_runnerDb: runnerDbHandle.db,
		});
		const starting = runner.start();
		try {
			const signal = await healthStarted.promise;
			await runner.stop();
			expect(signal?.aborted).toBe(true);
			await starting;
			expect(notices).toEqual([]);
			const callsAfterStop = fetchStub.mock.calls.length;
			await runner.takeAgent("agent-after-stop");
			expect(fetchStub).toHaveBeenCalledTimes(callsAfterStop);
		} finally {
			releaseHealth.resolve();
			await Promise.allSettled([starting, runner.stop()]);
			fetchStub.mockRestore();
		}
	});

	test("runner rejects start and shows update message on version mismatch", async () => {
		const dbHandle = await makeCorePgDb();
		const db = dbHandle.db;
		await seedBase(db);
		const server = await startTestServer(db);
		try {
			const notices: string[] = [];
			const runner = await startRunner({
				serverUrl: server.url,
				personKey: PERSON_KEY,
				dataDir: tempDataDir,
				agentExecution: makeFailingBoot(),
				mcpPort: await resolveFreePort(),
				clientVersion: "9.9.9",
				notifyDesktop: (text) => {
					notices.push(text);
				},
				_runnerDb: runnerDbHandle.db,
			});
			try {
				await expect(runner.start()).rejects.toThrow("Please update HyperIdle");
				expect(notices).toEqual([expect.stringContaining("Please update HyperIdle")]);
			} finally {
				await runner.stop();
			}
		} finally {
			await server.dispose();
			await dbHandle.close();
		}
	}, 30_000);
});

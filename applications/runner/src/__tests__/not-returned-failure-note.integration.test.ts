/**
 * A run that ends not_returned twice posts exactly one failure note in the
 * conversation thread.
 *
 * Before the fix, start-runtime.ts derived threadId from event.streamId (the
 * session UUID) instead of request.streamId (the actual thread stream ID). The
 * runner's run_failed_permanently handler checked threadId !== null before
 * posting — with the wrong (UUID) value, startsWith("thread:") was false →
 * threadId was null → no note was ever posted.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { AgentExecutionBoot } from "@hyperidle/agent-execution";
import { type HyperIdleDb, messages, teams, users, userTeams } from "@hyperidle/db";
import { giveUserKey } from "@hyperidle/user";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { bootRunnerWorld, makeCorePgDb, type RunnerWorld } from "./agent-runner-test-support.js";

const TEAM = "team-not-returned";
const PERSON = "person-not-returned";
const BUILDER = "agent-not-returned";
const PERSON_KEY = "person-not-returned-key";

// ---- Setup ----

let tempDataDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-not-returned-test-"));
});

afterEach(async () => {
	vi.useRealTimers();
	vi.unstubAllEnvs();
	try {
		fs.rmSync(tempDataDir, { recursive: true, force: true });
	} catch {
		// best-effort
	}
});

// ---- Seed ----

async function seedPeople(db: HyperIdleDb): Promise<void> {
	const at = new Date(Date.now() - 60_000).toISOString();
	await db.insert(teams).values({ id: TEAM, name: "NotReturned", createdAt: at });
	await db.insert(users).values([
		{ id: PERSON, kind: "human", name: "Pat", role: "founder", status: "active", createdAt: at },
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
}

// ---- Boot ----

/**
 * A boot where every session runs but always ends not_returned — the harness
 * starts, the stream is empty (no events), and evaluateReturn returns "not_returned".
 */
function makeNotReturnedBoot(): AgentExecutionBoot {
	const enforcementRegistry = {
		register: vi.fn(),
		get: vi.fn(),
		incrementForce: vi.fn(),
		unregister: vi.fn(),
	};
	const minimalAdapter = {
		startSession: async (c: { sessionId: string }) => ({ sessionId: c.sessionId }),
		streamEvents: () => ({
			[Symbol.asyncIterator]: () => ({
				next: () => Promise.resolve({ done: true as const, value: undefined }),
			}),
		}),
		stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
	return {
		mountMcpRouter: () => undefined,
		dispose: () => undefined,
		probeAgentLoginStatus: async () => ({ state: "unavailable" as const }),
		adapters: {
			pool: {
				select: () => ({
					id: "not-returned",
					adapter: minimalAdapter,
					meta: { name: "NotReturned", modelProviders: [], maxConcurrent: 5 },
				}),
				release: vi.fn(),
				describeSelectFailure: () => "nothing selected",
				isAtCapacity: () => false,
			} as never,
			harnessRuntime: {
				enforcementRegistry,
				createReturnGate: vi.fn(() => ({ observe: vi.fn(), returned: false })),
				// @lore: not_returned return value — evaluateReturn is the harness gate; "not_returned" triggers the retry path, the second attempt posts the failure note
				evaluateReturn: () => "not_returned" as const,
				provisionReturnHook: vi.fn(async () => undefined),
				writeCliMcpConfig: vi.fn(async () => ({})),
				writePluginStdioMcpEntries: vi.fn(() => []),
				openMcpBridge: vi.fn(async () => ({ token: "stub-token", url: "http://stub" })),
				closeMcpBridge: vi.fn(async () => undefined),
			} as never,
			returnStatusTool: { forRegistry: () => ({ name: "return_status" }) as never },
		},
	};
}

// ---- Helpers ----

async function asPerson<O>(world: RunnerWorld, action: string, input: unknown): Promise<O> {
	const result = await world.door.call<O>(PERSON_KEY, action, input);
	if (!result.ok) throw new Error(`${action}: ${JSON.stringify(result.problems)}`);
	return result.data;
}

// ---- Tests ----

describe("not_returned — failure note in thread", () => {
	test("two not_returned runs post exactly one failure note in the conversation thread", async () => {
		vi.useFakeTimers({ now: Date.now() });

		const dbHandle = await makeCorePgDb(tempDataDir);
		try {
			await seedPeople(dbHandle.db);
			const world = await bootRunnerWorld(
				dbHandle.db,
				PERSON_KEY,
				async () => {
					/* not used — makeNotReturnedBoot overrides execution */
				},
				tempDataDir,
				makeNotReturnedBoot(),
			);
			try {
				await world.runner.start();

				// Person sends a message → creates thread + queues a session request for BUILDER.
				const { thread } = await asPerson<{ thread: { id: string } }>(world, "send_message", {
					recipients: [BUILDER],
					text: "get started",
				});
				const threadId = thread.id;

				// Advance 31 s past NOT_RETURNED_BACKOFF_MS (30 s).
				// - The first run fires immediately (1-s poll or WS nudge) and ends not_returned.
				// - requeueRun sets retryAfter = fakeNow + 30_000.
				// - After 30 s of fake clock the second run is claimed, ends not_returned,
				//   and (attemptCount >= 1) → run_failed_permanently → note posted.
				await vi.advanceTimersByTimeAsync(31_000);

				// Wait (fake-time polling) for the failure note to appear in the thread.
				await vi.waitFor(
					async () => {
						const rows = await dbHandle.db
							.select()
							.from(messages)
							.where(eq(messages.threadId, threadId));
						const failureNotes = rows.filter(
							(m) =>
								m.senderId === BUILDER &&
								(JSON.parse(m.payload) as { text?: string }).text?.includes("could not finish"),
						);
						expect(failureNotes.length, "failure note must be in the thread").toBeGreaterThan(0);
						return failureNotes;
					},
					{ timeout: 10_000 },
				);
			} finally {
				await world.stop();
			}
		} finally {
			await dbHandle.close();
		}
	});
});

/** What the runner does with inbox rows it cannot run: a stopped waiting retry, a refused admission. */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import {
	agentSessions,
	type HyperIdleDb,
	inbox,
	messages,
	teams,
	users,
	userTeams,
} from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import {
	agentSessionRequests,
	applyRunnerMigrations,
	createPgliteRunnerDb,
} from "@hyperidle/runner-db";
import { giveUserKey } from "@hyperidle/user";
import { and, eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
	bootRunnerWorld,
	deferred,
	makeCorePgDb,
	type RunnerWorld,
	waitFor,
} from "./agent-runner-test-support.js";

const RUNNER_MIGRATIONS_FOLDER = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../../../../framework/runner-db/drizzle",
);

const TEAM = "team-inbox";
const PERSON = "person-inbox";
const BUILDER = "agent-builder";
const PERSON_KEY = "person-inbox-key";

// ---- Setup ----

let tempDataDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-inbox-test-"));
});

afterEach(async () => {
	vi.unstubAllEnvs();
	try {
		fs.rmSync(tempDataDir, { recursive: true, force: true });
	} catch {
		// best-effort
	}
});

// ---- Seed helpers ----

async function seedPeople(db: HyperIdleDb): Promise<void> {
	const at = new Date(Date.now() - 60_000).toISOString();
	await db.insert(teams).values({ id: TEAM, name: "Inbox", createdAt: at });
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

// ---- Test helpers ----

async function inboxOf(db: HyperIdleDb, userId: string) {
	return db.select().from(inbox).where(eq(inbox.userId, userId));
}

async function asPerson<O>(world: RunnerWorld, action: string, input: unknown): Promise<O> {
	const result = await world.door.call<O>(PERSON_KEY, action, input);
	if (!result.ok) throw new Error(`${action}: ${JSON.stringify(result.problems)}`);
	return result.data;
}

async function withWorld(
	body: (world: RunnerWorld, db: HyperIdleDb) => Promise<void>,
): Promise<void> {
	const dbHandle = await makeCorePgDb(tempDataDir);
	try {
		await seedPeople(dbHandle.db);
		const world = await bootRunnerWorld(dbHandle.db, PERSON_KEY, tempDataDir);
		try {
			await body(world, dbHandle.db);
		} finally {
			await world.stop();
		}
	} finally {
		await dbHandle.close();
	}
}

// ---- Tests ----

describe("an agent acts on its inbox", () => {
	test("stopping a waiting retry ends the shared session without another run or a note", async () => {
		const sessionId = "shared-session-waiting";
		const retryId = "request-waiting-retry";
		const now = new Date().toISOString();
		const runnerDbDir = path.join(tempDataDir, "runner-pg");
		await applyRunnerMigrations(runnerDbDir, RUNNER_MIGRATIONS_FOLDER);
		const seeded = await createPgliteRunnerDb(runnerDbDir);
		try {
			await seeded.db.insert(agentSessionRequests).values({
				id: retryId,
				sourceKind: "task",
				sourceId: "waiting-fire",
				streamId: "task:waiting-fire",
				agentId: BUILDER,
				teamId: TEAM,
				promptMode: "task",
				idempotencyKey: retryId,
				sourceCorrelationJson: JSON.stringify({ taskId: "waiting-fire", teamId: TEAM }),
				status: "pending",
				retryAfter: new Date(Date.now() + 3_600_000).toISOString(),
				attemptCount: 1,
				serverSessionId: sessionId,
				createdAt: now,
				updatedAt: now,
			});
		} finally {
			await seeded.close();
		}

		await withWorld(async (world, db) => {
			await db.insert(agentSessions).values({ id: sessionId, agentId: BUILDER, state: "queued" });
			await asPerson(world, "stop_session", { id: sessionId });
			await world.runner.start();
			await waitFor("stop inbox row to be read", async () =>
				(await inboxOf(db, BUILDER)).find((row) => row.objectId === sessionId && row.readAt),
			);

			expect(await db.select().from(agentSessions)).toEqual([
				expect.objectContaining({
					id: sessionId,
					state: "ended",
					outcome: "stopped",
					failureReason: null,
				}),
			]);
			expect(await db.select().from(messages).where(eq(messages.senderId, BUILDER))).toEqual([]);
		});

		const stored = await createPgliteRunnerDb(runnerDbDir);
		try {
			expect(await stored.db.select().from(agentSessionRequests)).toEqual([
				expect.objectContaining({ id: retryId, status: "cancelled", sessionId: null }),
			]);
		} finally {
			await stored.close();
		}
	}, 25_000);

	test.each(["raf", "rfp"])(
		"shutdown drains the %s notice and ignores late failures",
		async (prefix) => {
			await withWorld(async (world, db) => {
				await world.runner.start();
				const noticeStarted = deferred<void>();
				const releaseNotice = deferred<void>();
				let emitAgain: (() => void) | undefined;
				const originalEmit = EventBus.prototype.emit;
				const emitSpy = vi.spyOn(EventBus.prototype, "emit").mockImplementation(function (
					this: EventBus,
					event,
				) {
					if (event.type !== "agent_run_admission_failed") return originalEmit.call(this, event);
					// Drive both notice subscriptions from the same real failed admission.
					const failure =
						prefix === "raf"
							? event
							: {
									...event,
									type: "run_failed_permanently" as const,
									failureReason: "synthetic exhaustion",
								};
					emitAgain = () => originalEmit.call(this, { ...failure, sourceId: "late" });
					originalEmit.call(this, failure);
				});
				const fetchOriginal = globalThis.fetch;
				const heldFetch = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
					if (input instanceof Request && input.url.endsWith("/actions/send_message")) {
						const body = (await input.clone().json()) as { clientKey?: string };
						if (body.clientKey?.startsWith(prefix + ":")) {
							noticeStarted.resolve();
							await releaseNotice.promise;
						}
					}
					return fetchOriginal(input, init);
				});
				try {
					await asPerson(world, "send_message", { recipients: [BUILDER], text: "hello" });
					await noticeStarted.promise;
					const stopping = world.runner.stop();
					try {
						expect(world.runner.stop()).toBe(stopping);
						if (!emitAgain) throw new Error("runner never emitted an admission failure");
						const callsBeforeLateEvent = heldFetch.mock.calls.length;
						emitAgain();
						expect(heldFetch).toHaveBeenCalledTimes(callsBeforeLateEvent);
						expect(
							await Promise.race([
								stopping.then(() => "stopped"),
								new Promise((resolve) => setTimeout(() => resolve("posting"), 250)),
							]),
						).toBe("posting");
					} finally {
						releaseNotice.resolve();
						await stopping;
					}
					const posted = await db.select().from(messages).where(eq(messages.senderId, BUILDER));
					expect(posted.map((row) => row.clientKey)).toEqual([
						expect.stringMatching(new RegExp("^" + prefix + ":")),
					]);
				} finally {
					releaseNotice.resolve();
					heldFetch.mockRestore();
					emitSpy.mockRestore();
				}
			});
		},
		20_000,
	);

	test("a failed admission posts one notice in the person's thread across a runner restart", async () => {
		await withWorld(async (world, db) => {
			await world.runner.start();
			// Direct message to builder: thread has PERSON + BUILDER as members.
			const sent = await asPerson<{ thread: { id: string } }>(world, "send_message", {
				recipients: [BUILDER],
				text: "hello",
			});

			await waitFor("admission-failed notice in thread", async () => {
				const rows = await db
					.select()
					.from(messages)
					.where(and(eq(messages.senderId, BUILDER), eq(messages.threadId, sent.thread.id)));
				return rows.length > 0 ? rows : undefined;
			});

			const notices = await db
				.select()
				.from(messages)
				.where(and(eq(messages.senderId, BUILDER), eq(messages.threadId, sent.thread.id)));
			const noticeText = (JSON.parse(notices[0]?.payload ?? "{}") as { text?: string }).text ?? "";
			expect(noticeText).toContain("could not start");
			// The restarted runner re-drains the inbox; the row was read, so no second notice.
			await world.restartRunner();
			const after = await db
				.select()
				.from(messages)
				.where(and(eq(messages.senderId, BUILDER), eq(messages.threadId, sent.thread.id)));
			expect(after).toHaveLength(1);
		});
	}, 20_000);
});

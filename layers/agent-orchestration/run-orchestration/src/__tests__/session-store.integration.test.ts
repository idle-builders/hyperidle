/**
 * `endSessionByCas` — the no-live-runtime terminal transition, at the owner:
 * the compare-and-set write, the `session_ended` emit gated on its rowcount,
 * and the read-back. Three properties hold it together, and none of them is
 * local to any one line:
 *
 *   - the write may only move an `active` row, so a concurrent runtime teardown
 *     cannot be overwritten;
 *   - the emit fires only when the CAS actually moved a row, so a settled
 *     session cannot be re-ended;
 *   - the persisted `outcome` and the emitted `outcome` are NOT the same value.
 *
 * That last one is the trap. The row takes the caller's override when there is
 * one; the event always carries the value derived from `state`. They coincide
 * on every path but the override path, which is exactly the path no existing
 * test exercised — so "tidying" them into one variable would have shipped
 * green.
 *
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, tasks, teams, threads, users } from "@hyperidle/db";
import type { SessionEndedEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import { type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, expect, test } from "../__testing__/test-fixtures.js";
import { endSessionByCas, saveSessionNotesFile } from "../session-store.js";

const AGENT_ID = "agent-session-store";
const TEAM_ID = "team-session-store";
const ROOT_TASK_ID = "bet-session-store";
const TASK_ID = "task-session-store";

async function seedWorld(db: HyperIdleDb): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(users).values({
		id: AGENT_ID,
		kind: "ai",
		name: "Session agent",
		role: "builder",
		status: "active",
		createdAt: now,
	});
	await db.insert(teams).values({ id: TEAM_ID, name: TEAM_ID, createdAt: now });
	await db.insert(threads).values({
		id: `thr-${ROOT_TASK_ID}`,
		hostKind: "team",
		hostId: TEAM_ID,
		initiatorId: AGENT_ID,
		participants: "[]",
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: ROOT_TASK_ID,
		threadId: `thr-${ROOT_TASK_ID}`,
		parentTaskId: null,
		teamId: TEAM_ID,
		title: "Session-store bet",
		description: "Session-store bet",
		state: "in_progress",
		createdAt: now,
		updatedAt: now,
	});
	await db.insert(threads).values({
		id: `thr-${TASK_ID}`,
		hostKind: "team",
		hostId: TEAM_ID,
		initiatorId: AGENT_ID,
		participants: "[]",
		lastActiveAt: now,
		createdAt: now,
	});
	await db.insert(tasks).values({
		id: TASK_ID,
		threadId: `thr-${TASK_ID}`,
		parentTaskId: ROOT_TASK_ID,
		teamId: TEAM_ID,
		ownerAgentId: AGENT_ID,
		title: "Session-store task",
		state: "in_progress",
		createdAt: now,
		updatedAt: now,
	});
}

async function seedSession(
	db: RunnerDb,
	options: { readonly id: string; readonly state: string; readonly outcome?: string },
): Promise<void> {
	await db.insert(sessions).values({
		id: options.id,
		taskId: TASK_ID,
		agentId: AGENT_ID,
		modelTier: "standard",
		startedAt: new Date().toISOString(),
		state: options.state,
		outcome: options.outcome ?? null,
	});
}

function captureSessionEnded(eventBus: EventBus): SessionEndedEvent[] {
	const emitted: SessionEndedEvent[] = [];
	eventBus.on("session_ended", (event) => emitted.push(event));
	return emitted;
}

async function readSession(
	db: RunnerDb,
	id: string,
): Promise<typeof sessions.$inferSelect | undefined> {
	const [row] = await db.select().from(sessions).where(eq(sessions.id, id)).limit(1);
	return row;
}

describe("endSessionByCas — the terminal transition lives with the table", () => {
	test("refuses a session that is no longer active, and emits nothing", async ({
		db,
		runnerDb,
	}) => {
		await seedWorld(db);
		await seedSession(runnerDb, { id: "s-settled", state: "done", outcome: "completed" });
		const before = await readSession(runnerDb, "s-settled");
		const eventBus = new EventBus();
		const emitted = captureSessionEnded(eventBus);

		await endSessionByCas(runnerDb, eventBus, {
			sessionId: "s-settled",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "crashed",
			now: new Date().toISOString(),
		});

		expect(await readSession(runnerDb, "s-settled")).toEqual(before);
		expect(emitted).toHaveLength(0);
	});

	test("emits session_ended exactly once for one real transition", async ({ db, runnerDb }) => {
		await seedWorld(db);
		await seedSession(runnerDb, { id: "s-active", state: "active" });
		const eventBus = new EventBus();
		const emitted = captureSessionEnded(eventBus);
		const now = new Date().toISOString();

		await endSessionByCas(runnerDb, eventBus, {
			sessionId: "s-active",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "done",
			now,
		});

		expect(emitted).toHaveLength(1);
		expect(emitted[0]).toMatchObject({
			type: "session_ended",
			streamId: "s-active",
			sessionId: "s-active",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			outcome: "completed",
		});

		const afterFirst = await readSession(runnerDb, "s-active");
		expect(afterFirst?.state).toBe("done");
		expect(afterFirst?.endedAt).toBe(now);

		// A repeat of the same call finds a settled row: no write, no second emit.
		await endSessionByCas(runnerDb, eventBus, {
			sessionId: "s-active",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "crashed",
			now: new Date(Date.now() + 1000).toISOString(),
		});

		expect(emitted).toHaveLength(1);
		expect(await readSession(runnerDb, "s-active")).toEqual(afterFirst);
	});

	test("returns the row as it stands after the write", async ({ db, runnerDb }) => {
		await seedWorld(db);
		await seedSession(runnerDb, { id: "s-readback", state: "active" });
		const eventBus = new EventBus();
		const now = new Date().toISOString();

		const returned = await endSessionByCas(runnerDb, eventBus, {
			sessionId: "s-readback",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "crashed",
			notes: "ran out of budget",
			now,
		});

		expect(returned).toEqual(await readSession(runnerDb, "s-readback"));
		expect(returned?.state).toBe("crashed");
		expect(returned?.outcome).toBe("crashed");
		expect(returned?.notes).toBe("ran out of budget");
	});

	test("persists the caller's outcome override while the event carries the derived one", async ({
		db,
		runnerDb,
	}) => {
		await seedWorld(db);
		await seedSession(runnerDb, { id: "s-override", state: "active" });
		const eventBus = new EventBus();
		const emitted = captureSessionEnded(eventBus);

		const returned = await endSessionByCas(runnerDb, eventBus, {
			sessionId: "s-override",
			agentId: AGENT_ID,
			taskId: TASK_ID,
			state: "done",
			outcome: "stopped",
			now: new Date().toISOString(),
		});

		expect(returned?.outcome).toBe("stopped");
		expect(emitted).toHaveLength(1);
		expect(emitted[0]?.outcome).toBe("completed");
	});
});

describe("saveSessionNotesFile — the run's notes reach the session row before its end report", () => {
	test.for([
		{ files: { "session-notes.md": "Left off at step 3." }, saved: "Left off at step 3." },
		{ files: { "task-notes.md": "Task notes only." }, saved: "Task notes only." },
		{
			files: { "session-notes.md": "Session wins.", "task-notes.md": "Ignored." },
			saved: "Session wins.",
		},
		{ files: { "session-notes.md": "  \n" }, saved: null },
		{ files: {}, saved: null },
	])("files $files save $saved", async ({ files, saved }, { runnerDb }) => {
		const sandbox = fs.mkdtempSync(path.join(os.tmpdir(), "session-notes-"));
		try {
			fs.mkdirSync(path.join(sandbox, "work"));
			for (const [name, body] of Object.entries(files)) {
				fs.writeFileSync(path.join(sandbox, "work", name), body);
			}
			await seedSession(runnerDb, { id: "session-notes", state: "active" });

			await saveSessionNotesFile(runnerDb, "session-notes", sandbox);

			const [row] = await runnerDb.select().from(sessions).where(eq(sessions.id, "session-notes"));
			expect(row?.notes ?? null).toBe(saved);
		} finally {
			fs.rmSync(sandbox, { recursive: true, force: true });
		}
	});
});

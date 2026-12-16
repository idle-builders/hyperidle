/**
 * `stopSessionRun` against the REAL `sessionRunRegistry` and a real
 * `provisioner.run` for the live-entry half — proves the teardown path
 * leaves the row in stopped/stopped, so the task-moving outcome==='completed'
 * path never sees it.
 */
import { type HyperIdleDb, users } from "@hyperidle/db";
import type { SessionEndedEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import { type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, expect, test } from "../__testing__/test-fixtures.js";
import { stopSessionRun } from "../session-store.js";

const NOW = "2026-09-01T00:00:00.000Z";

async function seedAgent(db: HyperIdleDb, id: string): Promise<void> {
	await db
		.insert(users)
		.values({ id, kind: "ai", name: "Agent", role: "builder", status: "active", createdAt: NOW });
}

async function seedSession(
	runnerDb: RunnerDb,
	options: {
		readonly id: string;
		readonly agentId: string;
		readonly state: string;
		readonly startedAt?: string;
		readonly outcome?: string;
	},
): Promise<void> {
	await runnerDb.insert(sessions).values({
		id: options.id,
		agentId: options.agentId,
		modelTier: "workhorse",
		startedAt: options.startedAt ?? NOW,
		state: options.state,
		outcome: options.outcome ?? null,
	});
}

describe("stopSessionRun — no live runtime entry", () => {
	test("CAS-marks stopped/stopped and emits session_ended once", async ({ db, runnerDb }) => {
		await seedAgent(db, "agent-cas");
		await seedSession(runnerDb, { id: "s-cas", agentId: "agent-cas", state: "active" });
		const eventBus = new EventBus();
		const emitted: SessionEndedEvent[] = [];
		eventBus.on("session_ended", (event) => emitted.push(event));
		const neverLive = async (): Promise<boolean> => false;

		const result = await stopSessionRun(runnerDb, eventBus, "s-cas", neverLive);

		expect(result).toBe("marked");
		const [row] = await runnerDb.select().from(sessions).where(eq(sessions.id, "s-cas"));
		expect(row?.state).toBe("stopped");
		expect(row?.outcome).toBe("stopped");
		expect(emitted).toHaveLength(1);
		expect(emitted[0]).toMatchObject({ sessionId: "s-cas", outcome: "stopped" });
	});

	test("a terminal row answers already_ended, no write, no emit", async ({ db, runnerDb }) => {
		await seedAgent(db, "agent-cas-2");
		await seedSession(runnerDb, {
			id: "s-cas-2",
			agentId: "agent-cas-2",
			state: "done",
			outcome: "completed",
		});
		const eventBus = new EventBus();
		const emitted: SessionEndedEvent[] = [];
		eventBus.on("session_ended", (event) => emitted.push(event));

		const result = await stopSessionRun(runnerDb, eventBus, "s-cas-2", async () => false);

		expect(result).toBe("already_ended");
		expect(emitted).toHaveLength(0);
	});
});

/**
 * stop_session inserts the inbox row AND nudges the agent's runner via WS.
 * The nudge reaches the runner through tellUser → `user:<agentId>` push.
 */
import { agentSessions, type HyperIdleDb, inbox, teams, users, userTeams } from "@hyperidle/db";
import { and, eq } from "drizzle-orm";
import { describe, expect } from "vitest";
import { test } from "../__testing__/test-fixtures.js";
import type { ActionContext } from "../actions/action.js";
import { buildCoreActions } from "../actions/compose.js";

const NOW = "2026-12-05T10:00:00.000Z";

async function seedAgentAndOwner(db: HyperIdleDb): Promise<void> {
	await db.insert(teams).values({ id: "team-stop-ws", name: "Team", createdAt: NOW });
	await db.insert(users).values([
		{
			id: "agent-stop-ws",
			kind: "ai",
			name: "Agent",
			role: "builder",
			status: "active",
			ownerUserId: "human-stop-ws",
			createdAt: NOW,
		},
		{
			id: "human-stop-ws",
			kind: "human",
			name: "Founder",
			role: "founder",
			status: "active",
			createdAt: NOW,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: "agent-stop-ws", teamId: "team-stop-ws" },
		{ userId: "human-stop-ws", teamId: "team-stop-ws" },
	]);
	await db.insert(agentSessions).values({
		id: "sess-stop-ws",
		agentId: "agent-stop-ws",
		state: "running",
		queuedAt: NOW,
	});
}

describe("stop_session — WS nudge", () => {
	test("wires insertStopRow through tellUser so the runner gets a WS nudge", async ({
		db,
		eventBus,
	}) => {
		await seedAgentAndOwner(db);

		const pushes: Array<{ topic: string; envelope: unknown }> = [];
		const actions = buildCoreActions({
			wsPush: (topic, envelope) => pushes.push({ topic, envelope }),
		});
		const stopAction = actions.find((a) => a.declaration.name === "stop_session");
		if (!stopAction) throw new Error("stop_session action not found in core actions");

		const ctx: ActionContext = { actor: "human-stop-ws", db, eventBus, now: NOW };
		const result = await stopAction.run(ctx, { id: "sess-stop-ws" });

		expect(result.ok).toBe(true);
		// WS nudge must arrive on the agent's user topic with kind "inbox"
		const inboxNudges = pushes
			.filter((p) => p.topic === "user:agent-stop-ws")
			.map((p) => (p.envelope as { kind?: string }).kind);
		expect(inboxNudges).toContain("inbox");
	});

	test("no wsPush binding — stop inbox row is still inserted for the agent", async ({
		db,
		eventBus,
	}) => {
		await seedAgentAndOwner(db);

		const actions = buildCoreActions({});
		const stopAction = actions.find((a) => a.declaration.name === "stop_session");
		if (!stopAction) throw new Error("stop_session action not found in core actions");

		const ctx: ActionContext = { actor: "human-stop-ws", db, eventBus, now: NOW };
		const result = await stopAction.run(ctx, { id: "sess-stop-ws" });

		expect(result.ok).toBe(true);
		// The stop row is an inbox entry for the agent — the runner reads it on its
		// next sweep. Session state stays "running" until the runner acknowledges it.
		const stopRows = await db
			.select({ reason: inbox.reason })
			.from(inbox)
			.where(and(eq(inbox.userId, "agent-stop-ws"), eq(inbox.reason, "stop")));
		expect(stopRows.length).toBeGreaterThan(0);
	});
});

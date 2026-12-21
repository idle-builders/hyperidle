import { tasks, users } from "@hyperidle/db";
import { test as base, expect } from "@hyperidle/db/test-fixtures";
import { type RunnerDb, sessions } from "@hyperidle/runner-db";
import { checkin, checkout } from "@hyperidle/runner-db/test-fixtures";
import { eq } from "drizzle-orm";
import { seedRootTask, seedTask, seedTeam } from "../seeding.js";
import type { JudgeContext } from "../types.js";
import { handoffToScenarios } from "./handoff-to.js";

const test = base.extend<{ runnerDb: RunnerDb }>({
	runnerDb: async ({}, use) => {
		const instance = await checkout();
		try {
			await use(instance.db);
		} finally {
			checkin(instance);
		}
	},
});

test.for([
	{ name: "missing session", outcome: undefined, owner: "peer", secondAgentId: "peer", score: 0 },
	{ name: "pending session", outcome: null, owner: "peer", secondAgentId: "peer", score: 0 },
	{ name: "missing task", outcome: "completed", owner: undefined, secondAgentId: "peer", score: 0 },
	{ name: "unassigned task", outcome: "completed", owner: null, secondAgentId: "peer", score: 0 },
	{
		name: "original owner",
		outcome: "completed",
		owner: "sender",
		secondAgentId: "peer",
		score: 0,
	},
	{ name: "human owner", outcome: "completed", owner: "human", secondAgentId: undefined, score: 0 },
	{ name: "wrong agent", outcome: "completed", owner: "other", secondAgentId: "peer", score: 0 },
	{
		name: "transferred task",
		outcome: "completed",
		owner: "peer",
		secondAgentId: "peer",
		score: 1,
	},
])(
	"handoff judges score $name as $score",
	async ({ outcome, owner, secondAgentId, score }, { db, runnerDb }) => {
		const { teamId } = await seedTeam(db);
		const agentId = "sender";
		const now = new Date().toISOString();
		await db.insert(users).values([
			{ id: agentId, name: agentId, role: "builder", kind: "ai", status: "active", createdAt: now },
			{ id: "peer", name: "peer", role: "builder", kind: "ai", status: "active", createdAt: now },
			{ id: "other", name: "other", role: "builder", kind: "ai", status: "active", createdAt: now },
			{
				id: "human",
				name: "human",
				role: "founder",
				kind: "human",
				status: "active",
				createdAt: now,
			},
		]);
		const { rootTaskId } = await seedRootTask(db, { teamId, description: "Root" });
		const seed = await seedTask(db, {
			teamId,
			parentTaskId: rootTaskId,
			ownerAgentId: agentId,
			title: "Task",
		});
		const taskId = owner === undefined ? "missing" : seed.taskId;
		if (owner !== undefined)
			await db.update(tasks).set({ ownerAgentId: owner }).where(eq(tasks.id, taskId));
		const sessionId = "session";
		if (outcome !== undefined)
			await runnerDb.insert(sessions).values({
				id: sessionId,
				taskId,
				agentId,
				modelTier: "mid",
				startedAt: now,
				state: outcome ? "done" : "running",
				outcome,
			});
		const seedResult =
			secondAgentId !== undefined
				? { teamId, agentId, taskId, rootTaskId, secondAgentId }
				: { teamId, agentId, taskId, rootTaskId };
		const ctx: JudgeContext = {
			db,
			runnerDb,
			seedResult,
			triggerResult: { sessionId, taskId, outcome: "completed", durationMs: 0 },
			judgeModel: { model: "", apiKey: "", baseUrl: "" },
		};
		const scenarios = handoffToScenarios.filter((s) => s.feature === "edit_task");
		expect(scenarios).toHaveLength(5);
		for (const scenario of scenarios) {
			const judge = scenario.rubric.dimensions.find((d) => d.id === "handoff_called");
			if (!judge) throw new Error(`No handoff judge for ${scenario.id}`);
			expect((await judge.judge(ctx)).score, scenario.id).toBe(score);
		}
	},
);

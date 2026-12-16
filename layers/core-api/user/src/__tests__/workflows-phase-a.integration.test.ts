/**
 * Integration proof for Phase A workflow findings:
 *   #2 — workflow fire calls editTask with flat (not nested) input
 *   #3 — edit_workflow enforces team boundary
 *   #4 — WorkflowFilterSchema allows objectId + state together
 *   #6 — follow dedup: one person with broad + specific follow gets one inbox row
 */
import {
	changes,
	follows,
	type HyperIdleDb,
	teams,
	users,
	userTeams,
	workflows,
} from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { WorkflowView } from "@hyperidle/domain-model";
import { EventBus } from "@hyperidle/event-bus";
import type { ActionContext } from "../action-types.js";
import { registerFollowFire } from "../follow-fire.js";
import { listInboxRows } from "../follows-store.js";
import { createWorkflowActions } from "../workflow-actions.js";
import type { WorkflowFireDeps } from "../workflow-fire.js";
import { registerWorkflowFire } from "../workflow-fire.js";
import { NOW, runnerFor } from "./_helpers.js";

const LATER = "2026-01-01T00:00:01.000Z";

async function seedTeam(db: HyperIdleDb, id: string): Promise<void> {
	await db.insert(teams).values({ id, name: id, createdAt: NOW });
}

async function seedAgent(db: HyperIdleDb, userId: string, teamId: string): Promise<void> {
	await db.insert(users).values({
		id: userId,
		kind: "ai",
		name: userId,
		role: "builder",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId, teamId });
}

async function seedPerson(db: HyperIdleDb, userId: string, teamId: string): Promise<void> {
	await db.insert(users).values({
		id: userId,
		kind: "human",
		name: userId,
		role: "member",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId, teamId });
}

function ctxFor(db: HyperIdleDb, actor: string): ActionContext {
	return { actor, db, eventBus: new EventBus(), now: NOW };
}

// ---------------------------------------------------------------------------
// Finding #2 — workflow fire calls editTask with flat fields
// ---------------------------------------------------------------------------
describe("workflow fire — editTask receives flat input", () => {
	test("fires task creation with title and teamId at top level", async ({ db }) => {
		await seedTeam(db, "t-fire");
		await seedAgent(db, "agent-fire", "t-fire");

		await db.insert(workflows).values({
			id: "wf-fire",
			teamId: "t-fire",
			name: "Nightly report",
			event: "task.created",
			filter: null,
			schedule: null,
			paused: false,
			nextRunAt: null,
			steps: JSON.stringify([{ who: { type: "agent", agentId: "agent-fire" } }]),
			createdAt: NOW,
			updatedAt: NOW,
		});

		const captured: unknown[] = [];
		const deps: WorkflowFireDeps = {
			editTask: async (_ctx, input) => {
				captured.push(input);
				return { ok: true as const, data: { id: "task-new" } };
			},
		};

		const eventBus = new EventBus();
		const dispose = registerWorkflowFire(db, eventBus, deps);
		try {
			eventBus.emit({
				type: "task.created",
				streamId: "task-1",
				timestamp: Date.now(),
				change: {
					id: "chg-1",
					object: "task",
					objectId: "task-1",
					kind: "created",
					at: LATER,
					actor: "u-someone-else",
					before: null,
					after: { title: "Seed task" },
				},
			});
			// Let the async fire handler complete.
			await new Promise<void>((resolve) => setTimeout(resolve, 50));
		} finally {
			dispose();
		}

		expect(captured).toHaveLength(1);
		const input = captured[0] as Record<string, unknown>;
		// Flat: title and teamId at top level, not nested in {add:[...]}
		expect(typeof input.title).toBe("string");
		expect(input.teamId).toBe("t-fire");
		expect(input.add).toBeUndefined();
	});
});

// ---------------------------------------------------------------------------
// Finding #3 — edit_workflow enforces team boundary
// ---------------------------------------------------------------------------
describe("edit_workflow — team boundary", () => {
	test("actor outside the workflow's team is rejected", async ({ db }) => {
		await seedTeam(db, "t-owner");
		await seedTeam(db, "t-other");
		await seedAgent(db, "agent-owner", "t-owner");
		await seedAgent(db, "agent-other", "t-other");
		await seedAgent(db, "agent-step", "t-owner");

		const actions = createWorkflowActions({});
		const editWorkflow = runnerFor<unknown, WorkflowView[]>(actions, "edit_workflow");

		// Create in t-owner as agent-owner
		const created = await editWorkflow(ctxFor(db, "agent-owner"), {
			add: [
				{
					teamId: "t-owner",
					name: "Owner WF",
					event: "task.created",
					steps: [{ who: { type: "agent", agentId: "agent-step" } }],
				},
			],
		});
		expect(created.ok).toBe(true);
		if (!created.ok) return;
		const wfId = created.data[0]?.id ?? "";

		// Try to edit as agent in t-other
		const result = await editWorkflow(ctxFor(db, "agent-other"), {
			change: [{ id: wfId, name: "Hijacked" }],
		});
		expect(result.ok).toBe(false);
		if (result.ok) return;
		expect(result.problems[0]?.code).toBe("forbidden");
	});

	test("actor inside the workflow's team can edit it", async ({ db }) => {
		await seedTeam(db, "t-same");
		await seedAgent(db, "agent-creator", "t-same");
		await seedAgent(db, "agent-colleague", "t-same");
		await seedAgent(db, "agent-runner", "t-same");

		const actions = createWorkflowActions({});
		const editWorkflow = runnerFor<unknown, WorkflowView[]>(actions, "edit_workflow");

		const created = await editWorkflow(ctxFor(db, "agent-creator"), {
			add: [
				{
					teamId: "t-same",
					name: "Team WF",
					event: "task.created",
					steps: [{ who: { type: "agent", agentId: "agent-runner" } }],
				},
			],
		});
		expect(created.ok).toBe(true);
		if (!created.ok) return;
		const wfId = created.data[0]?.id ?? "";

		const result = await editWorkflow(ctxFor(db, "agent-colleague"), {
			change: [{ id: wfId, name: "Renamed by colleague" }],
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		expect(result.data[0]?.name).toBe("Renamed by colleague");
	});
});

// ---------------------------------------------------------------------------
// Finding #4 — WorkflowFilterSchema allows objectId + state together
// ---------------------------------------------------------------------------
describe("edit_workflow — filter with objectId and state together", () => {
	test("accepts both objectId and state in a single filter", async ({ db }) => {
		await seedTeam(db, "t-filter");
		await seedAgent(db, "agent-filter", "t-filter");
		await seedAgent(db, "agent-filter-step", "t-filter");

		const actions = createWorkflowActions({});
		const editWorkflow = runnerFor<unknown, WorkflowView[]>(actions, "edit_workflow");

		const result = await editWorkflow(ctxFor(db, "agent-filter"), {
			add: [
				{
					teamId: "t-filter",
					name: "Done-filter WF",
					event: "task.changed",
					filter: { objectId: "task-x", state: "done" },
					steps: [{ who: { type: "agent", agentId: "agent-filter-step" } }],
				},
			],
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const wf = result.data[0];
		expect(wf?.filter).toEqual({ objectId: "task-x", state: "done" });
	});
});

// ---------------------------------------------------------------------------
// Finding #6 — follow dedup: broad + specific follow → one inbox row
// ---------------------------------------------------------------------------
describe("follow fire — dedup: one inbox row for broad + specific follow", () => {
	test("one inbox row even when person has both a broad and an object-specific follow", async ({
		db,
	}) => {
		await seedTeam(db, "t-dedup");
		await seedPerson(db, "person-dedup", "t-dedup");
		// The actor needs to exist as a valid user (FK on changes.actor)
		await db.insert(users).values({
			id: "actor-dedup",
			kind: "human",
			name: "actor-dedup",
			role: "member",
			status: "active",
			createdAt: NOW,
		});
		// The change row must exist for the inbox FK (inbox.change_id refs changes.id)
		await db.insert(changes).values({
			id: "chg-dedup",
			object: "task",
			objectId: "task-dedup",
			kind: "changed",
			actor: "actor-dedup",
			before: JSON.stringify({ state: "accepted" }),
			after: JSON.stringify({ state: "done" }),
			at: NOW,
		});

		const BEFORE = "2025-12-31T00:00:00.000Z";

		// Broad: "Something I follow changes" gating follow (hearsFollows requires this)
		await db.insert(follows).values({
			id: "f-gate",
			userId: "person-dedup",
			event: "followed.changed",
			objectId: null,
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});
		// Broad follow for task.changed (objectId null)
		await db.insert(follows).values({
			id: "f-broad",
			userId: "person-dedup",
			event: "task.changed",
			objectId: null,
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});
		// Object-specific follow for the same task
		await db.insert(follows).values({
			id: "f-specific",
			userId: "person-dedup",
			event: "task.changed",
			objectId: "task-dedup",
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});

		const eventBus = new EventBus();
		const dispose = registerFollowFire(db, eventBus, {
			searchTasks: async (_ctx, input) => ({
				ok: true as const,
				data: input.ids.map((id) => ({
					id,
					teamId: "t-dedup",
					ownerAgentId: null,
					startedBy: null,
				})),
			}),
			searchThreads: async () => ({ ok: true as const, data: [] }),
			searchDocuments: async () => ({ ok: true as const, data: [] }),
		});

		try {
			eventBus.emit({
				type: "task.changed",
				streamId: "task-dedup",
				timestamp: Date.now(),
				change: {
					id: "chg-dedup",
					object: "task",
					objectId: "task-dedup",
					kind: "changed",
					at: NOW,
					actor: "actor-dedup",
					before: { state: "accepted" },
					after: { state: "done" },
				},
			});
			// Let the async fire handler complete.
			await new Promise<void>((resolve) => setTimeout(resolve, 100));
		} finally {
			dispose();
		}

		const rows = await listInboxRows(db, { userId: "person-dedup" });
		// Both follows matched the same change — only one row because the key is per-change
		expect(rows).toHaveLength(1);
	});
});

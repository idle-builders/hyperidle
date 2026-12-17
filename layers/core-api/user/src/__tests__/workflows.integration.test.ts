/**
 * Workflow clock, edit_workflow and follow fire over a real DB, with small fakes for the
 * task and document ports the user module does not own. End-to-end firing through the real
 * app lives in core-api's workflow-fire.integration.test.ts.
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
import type { DocumentRow, WorkflowView } from "@hyperidle/domain-model";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { EventBus } from "@hyperidle/event-bus";
import { eq } from "drizzle-orm";
import type { ActionContext } from "../action-types.js";
import { registerFollowFire } from "../follow-fire.js";
import { listInboxRows } from "../follows-store.js";
import { createWorkflowActions } from "../workflow-actions.js";
import type { WorkflowClockDeps } from "../workflow-clock.js";
import { tick } from "../workflow-clock.js";
import type { WorkflowFireDeps } from "../workflow-fire.js";
import { claimWorkflowRun } from "../workflows-store.js";
import { NOW, runnerFor } from "./_helpers.js";

const PAST = "2020-01-01T00:00:00.000Z";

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

/** Fake searchDocuments: returns empty unless the prompt slot for a specific workflowId is requested. */
function fakeSearchDocuments(
	promptByWorkflowId: Record<string, { id: string; body: string }>,
): WorkflowFireDeps["searchDocuments"] {
	return async (_ctx, input) => {
		if (
			input.parent?.kind === "workflow" &&
			input.parent.id !== undefined &&
			input.slot === "prompt"
		) {
			const doc = promptByWorkflowId[input.parent.id];
			if (doc) {
				return {
					ok: true as const,
					// Cast: fake only carries the fields workflow-fire reads (id, body, slot)
					data: [
						{
							id: doc.id,
							body: doc.body,
							slot: "prompt",
							parentKind: "workflow",
							parentId: input.parent.id,
							scopeKind: "team",
							scopeId: null,
							title: "Prompt",
							format: "markdown",
							status: "active",
							version: 1,
							createdAt: NOW,
							updatedAt: NOW,
							updatedBy: SYSTEM_ACTOR_ID,
						},
					] as unknown as readonly DocumentRow[],
				};
			}
		}
		return { ok: true as const, data: [] as unknown as readonly DocumentRow[] };
	};
}

// ---------------------------------------------------------------------------
describe("workflow clock — fires task with prompt body and sourceDocumentId", () => {
	test("tick picks up prompt doc and passes body + sourceDocumentId to editTask", async ({
		db,
	}) => {
		await seedTeam(db, "t-clock");
		await seedAgent(db, "agent-clock", "t-clock");

		const wfId = "wf-clock";
		await db.insert(workflows).values({
			id: wfId,
			teamId: "t-clock",
			name: "Nightly codex run",
			event: null,
			filter: null,
			schedule: "0 0 * * *",
			paused: false,
			nextRunAt: PAST, // in the past — due on next tick
			steps: JSON.stringify([{ who: { type: "program", program: "codex" } }]),
			createdAt: NOW,
			updatedAt: NOW,
		});

		const docId = "doc-clock-prompt";
		const promptBody = "Run the full test suite and report results.";

		const captured: unknown[] = [];
		const eventBus = new EventBus();
		const deps: WorkflowClockDeps = {
			editTask: async (_ctx, input) => {
				captured.push(input);
				return { ok: true as const, data: { id: "task-clock-new" } };
			},
			searchDocuments: fakeSearchDocuments({ [wfId]: { id: docId, body: promptBody } }),
		};

		await tick(db, eventBus, deps);

		expect(captured).toHaveLength(1);
		const input = captured[0] as Record<string, unknown>;
		expect(input.sourceDocumentId).toBe(docId);
		expect(typeof input.description).toBe("string");
		expect((input.description as string).startsWith(promptBody)).toBe(true);
	});
});

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
describe("edit_workflow — team boundary", () => {
	test("actor outside the workflow's team can neither change nor remove it", async ({ db }) => {
		await seedTeam(db, "t-owner");
		await seedTeam(db, "t-other");
		await seedAgent(db, "agent-owner", "t-owner");
		await seedAgent(db, "agent-other", "t-other");
		await seedAgent(db, "agent-step", "t-owner");

		const actions = createWorkflowActions({
			editDocument: async () => ({
				ok: false as const,
				problems: [{ code: "unused", message: "" }],
			}),
			searchDocuments: async () => ({ ok: true as const, data: [] }),
			hasUnfinishedWorkflowTasks: async () => false,
			onPluginPartEdited: async () => undefined,
		});
		const editWorkflow = runnerFor<unknown, WorkflowView[]>(actions, "edit_workflow");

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

		const codes = [];
		for (const input of [{ change: [{ id: wfId, name: "Hijacked" }] }, { remove: [wfId] }]) {
			const result = await editWorkflow(ctxFor(db, "agent-other"), input);
			codes.push(result.ok ? null : result.problems[0]?.code);
		}
		expect(codes).toEqual(["forbidden", "forbidden"]);
		expect(await db.select().from(workflows)).toHaveLength(1);
	});

	test("actor inside the workflow's team can edit it", async ({ db }) => {
		await seedTeam(db, "t-same");
		await seedAgent(db, "agent-creator", "t-same");
		await seedAgent(db, "agent-colleague", "t-same");
		await seedAgent(db, "agent-runner", "t-same");

		const actions = createWorkflowActions({
			editDocument: async () => ({
				ok: false as const,
				problems: [{ code: "unused", message: "" }],
			}),
			searchDocuments: async () => ({ ok: true as const, data: [] }),
			hasUnfinishedWorkflowTasks: async () => false,
			onPluginPartEdited: async () => undefined,
		});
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
describe("edit_workflow — filter with objectId and state together", () => {
	test("accepts both objectId and state in a single filter", async ({ db }) => {
		await seedTeam(db, "t-filter");
		await seedAgent(db, "agent-filter", "t-filter");
		await seedAgent(db, "agent-filter-step", "t-filter");

		const actions = createWorkflowActions({
			editDocument: async () => ({
				ok: false as const,
				problems: [{ code: "unused", message: "" }],
			}),
			searchDocuments: async () => ({ ok: true as const, data: [] }),
			hasUnfinishedWorkflowTasks: async () => false,
			onPluginPartEdited: async () => undefined,
		});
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

		// A new event its kept state filter can never match is refused, not silently stranded.
		const moved = await editWorkflow(ctxFor(db, "agent-filter"), {
			change: [{ id: wf?.id, event: "document.changed" }],
		});
		expect(moved.ok ? null : moved.problems[0]?.code).toBe("invalid_filter");

		const scheduled = await editWorkflow(ctxFor(db, "agent-filter"), {
			change: [{ id: wf?.id, schedule: "0 9 * * *" }],
		});
		expect(scheduled.ok ? scheduled.data[0]?.filter : scheduled.problems).toBeNull();

		const invalid = await editWorkflow(ctxFor(db, "agent-filter"), {
			change: [{ id: wf?.id, event: "task.changed", schedule: "0 9 * * *" }],
		});
		expect(invalid.ok ? null : invalid.problems[0]?.code).toBe("trigger_exclusive");

		// Back to an event with a state filter, then clearing that filter in the same change
		// as a new event is how to move it to an event the filter could not match.
		await editWorkflow(ctxFor(db, "agent-filter"), {
			change: [{ id: wf?.id, event: "task.changed", filter: { state: "done" } }],
		});
		const cleared = await editWorkflow(ctxFor(db, "agent-filter"), {
			change: [{ id: wf?.id, event: "document.changed", filter: null }],
		});
		expect(
			cleared.ok ? [cleared.data[0]?.event, cleared.data[0]?.filter] : cleared.problems,
		).toEqual(["document.changed", null]);
	});
});

// ---------------------------------------------------------------------------
describe("workflow clock — one firing per due run", () => {
	test("only one clock claims a due run, and neither can claim a paused run", async ({ db }) => {
		await seedTeam(db, "t-claim");
		await db.insert(workflows).values({
			id: "wf-claim",
			teamId: "t-claim",
			name: "Daily",
			schedule: "0 9 * * *",
			nextRunAt: PAST,
			steps: "[]",
			createdAt: PAST,
			updatedAt: PAST,
		});
		const next = { nextRunAt: NOW, updatedAt: NOW };
		const won = await Promise.all([
			claimWorkflowRun(db, "wf-claim", PAST, next),
			claimWorkflowRun(db, "wf-claim", PAST, next),
		]);
		expect(won.filter(Boolean)).toHaveLength(1);

		await db.update(workflows).set({ paused: true }).where(eq(workflows.id, "wf-claim"));
		expect(await claimWorkflowRun(db, "wf-claim", NOW, { ...next, nextRunAt: null })).toBe(false);
	});
});

// ---------------------------------------------------------------------------
describe("follow fire — dedup: one inbox row per change", () => {
	test("one inbox row when a broad follow, an object follow and a reason all match", async ({
		db,
	}) => {
		await seedTeam(db, "t-dedup");
		await seedPerson(db, "person-dedup", "t-dedup");
		await db.insert(users).values({
			id: "actor-dedup",
			kind: "human",
			name: "actor-dedup",
			role: "member",
			status: "active",
			createdAt: NOW,
		});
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

		await db.insert(follows).values({
			id: "f-gate",
			userId: "person-dedup",
			event: "followed.changed",
			objectId: null,
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});
		await db.insert(follows).values({
			id: "f-broad",
			userId: "person-dedup",
			event: "task.changed",
			objectId: null,
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});
		await db.insert(follows).values({
			id: "f-reason",
			userId: "person-dedup",
			event: "started.done_or_stuck",
			objectId: null,
			paused: false,
			createdAt: BEFORE,
			updatedAt: BEFORE,
		});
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
					startedBy: "person-dedup",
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
			await new Promise<void>((resolve) => setTimeout(resolve, 100));
		} finally {
			dispose();
		}

		const rows = await listInboxRows(db, { userId: "person-dedup" });
		expect(rows).toHaveLength(1);
	});
});

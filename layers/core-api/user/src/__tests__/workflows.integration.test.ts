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
	workflowSteps,
	workflows,
} from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { DocumentRow, WorkflowView } from "@hyperidle/domain-model";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { EventBus } from "@hyperidle/event-bus";
import type { ActionContext } from "../action-types.js";
import { registerFollowFire } from "../follow-fire.js";
import { listInboxRows } from "../follows-store.js";
import { createWorkflowActions } from "../workflow-actions.js";
import type { WorkflowClockDeps } from "../workflow-clock.js";
import { startWorkflowClock } from "../workflow-clock.js";
import type { WorkflowFireDeps } from "../workflow-fire.js";
import { claimStepRun } from "../workflows-store.js";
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

const NO_DOCS: WorkflowFireDeps["searchDocuments"] = async () => ({
	ok: true as const,
	data: [] as unknown as readonly DocumentRow[],
});

function workflowActions(): ReturnType<typeof runnerFor<unknown, WorkflowView[]>> {
	const actions = createWorkflowActions({
		editDocument: async () => ({ ok: false as const, problems: [{ code: "unused", message: "" }] }),
		searchDocuments: NO_DOCS,
		onPluginPartEdited: async () => undefined,
		runStep: async () => ({ ok: true as const, data: undefined }),
	});
	return runnerFor<unknown, WorkflowView[]>(actions, "edit_workflow");
}

async function seedScheduledStep(db: HyperIdleDb, id: string, teamId: string): Promise<void> {
	await db
		.insert(workflows)
		.values({ id, teamId, name: "Nightly codex run", createdAt: NOW, updatedAt: NOW });
	await db.insert(workflowSteps).values({
		id,
		workflowId: id,
		position: 0,
		who: JSON.stringify({ type: "program", program: "codex" }),
		schedule: "0 0 * * *",
		nextRunAt: PAST,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

// ---------------------------------------------------------------------------
describe("workflow clock", () => {
	test("a due step fires a task with its prompt and marks it as made by that step", async ({
		db,
	}) => {
		await seedTeam(db, "t-clock");
		await seedScheduledStep(db, "wf-clock", "t-clock");
		const captured: Record<string, unknown>[] = [];
		let admit!: () => void;
		const admitted = new Promise<void>((resolve) => {
			admit = resolve;
		});
		let release!: () => void;
		const held = new Promise<void>((resolve) => {
			release = resolve;
		});
		const deps: WorkflowClockDeps = {
			editTask: async (_ctx, input) => {
				admit();
				await held;
				captured.push(input as unknown as Record<string, unknown>);
				return { ok: true as const, data: { task: { id: "task-clock-new" } } };
			},
			searchDocuments: fakeSearchDocuments({
				"wf-clock": { id: "doc-clock-prompt", body: "Run the full test suite." },
			}),
			askPerson: async () => undefined,
		};

		const clock = startWorkflowClock(db, new EventBus(), deps, { tickIntervalMs: 5 });
		try {
			await admitted;
			let finished = false;
			const stop = clock.stop().then(() => {
				finished = true;
			});
			await new Promise<void>((resolve) => setImmediate(resolve));
			expect(finished).toBe(false);
			release();
			await stop;
		} finally {
			release();
			await clock.stop();
		}

		expect(
			captured.map((c) => [c.sourceDocumentId, c.workflowId, c.workflowStepId, c.program]),
		).toEqual([["doc-clock-prompt", "wf-clock", "wf-clock", "codex"]]);
		expect(String(captured[0]?.description).startsWith("Run the full test suite.")).toBe(true);
	});

	test("only one clock claims a due run", async ({ db }) => {
		await seedTeam(db, "t-claim");
		await seedScheduledStep(db, "wf-claim", "t-claim");
		const next = { nextRunAt: NOW, updatedAt: NOW };
		const won = await Promise.all([
			claimStepRun(db, "wf-claim", PAST, next),
			claimStepRun(db, "wf-claim", PAST, next),
		]);
		expect(won.filter(Boolean)).toHaveLength(1);
	});
});

// ---------------------------------------------------------------------------
describe("edit_workflow", () => {
	test("actor outside the workflow's team can neither change nor remove it", async ({ db }) => {
		await seedTeam(db, "t-owner");
		await seedTeam(db, "t-other");
		await seedAgent(db, "agent-owner", "t-owner");
		await seedAgent(db, "agent-other", "t-other");
		await seedAgent(db, "agent-step", "t-owner");
		const editWorkflow = workflowActions();

		const created = await editWorkflow(ctxFor(db, "agent-owner"), {
			add: [
				{
					teamId: "t-owner",
					name: "Owner WF",
					steps: [{ who: { type: "agent", agentId: "agent-step" }, event: "task.created" }],
				},
			],
		});
		const wfId = created.ok ? (created.data[0]?.id ?? "") : "";

		const codes = [];
		for (const input of [{ change: [{ id: wfId, name: "Hijacked" }] }, { remove: [wfId] }]) {
			const result = await editWorkflow(ctxFor(db, "agent-other"), input);
			codes.push(result.ok ? null : result.problems[0]?.code);
		}
		expect(codes).toEqual(["forbidden", "forbidden"]);
		expect(await db.select().from(workflows)).toHaveLength(1);
	});

	test.for([
		[
			"an event and a schedule at once",
			[
				{
					who: { type: "program", program: "claude" },
					event: "task.created",
					schedule: "0 9 * * *",
				},
			],
			"trigger_exclusive",
		],
		[
			"a state filter on a document event",
			[
				{
					who: { type: "program", program: "claude" },
					event: "document.changed",
					filter: { state: "done" },
				},
			],
			"invalid_filter",
		],
		[
			"a step filter on another event than task.changed",
			[
				{ id: "s1", who: { type: "program", program: "claude" } },
				{
					who: { type: "program", program: "codex" },
					event: "task.created",
					filter: { step: "s1" },
				},
			],
			"invalid_filter",
		],
		[
			"a step filter naming no step of the workflow",
			[
				{
					who: { type: "program", program: "claude" },
					event: "task.changed",
					filter: { step: "elsewhere" },
				},
			],
			"invalid_filter",
		],
		["a person who is an agent", [{ who: { type: "person", userId: "agent-v" } }], "not_a_person"],
		["an unknown program", [{ who: { type: "program", program: "nope" } }], "unknown_program"],
	] as const)("refuses a step with %s", async ([, steps, code], { db }) => {
		await seedTeam(db, "t-v");
		await seedAgent(db, "agent-v", "t-v");
		const result = await workflowActions()(ctxFor(db, "agent-v"), {
			add: [{ teamId: "t-v", name: "Bad", steps }],
		});
		expect(result.ok ? null : result.problems[0]?.code).toBe(code);
		expect(await db.select().from(workflows)).toHaveLength(0);
	});

	test("a step chained to an earlier one by its new id, and steps kept, added and removed by id", async ({
		db,
	}) => {
		await seedTeam(db, "t-chain");
		await seedPerson(db, "finn", "t-chain");
		const editWorkflow = workflowActions();
		const made = await editWorkflow(ctxFor(db, "finn"), {
			add: [
				{
					teamId: "t-chain",
					name: "Ship",
					steps: [
						{ id: "build", who: { type: "program", program: "claude" } },
						{
							id: "check",
							who: { type: "program", program: "codex" },
							event: "task.changed",
							filter: { step: "build", state: "done" },
						},
					],
				},
			],
		});
		const wf = made.ok ? made.data[0] : undefined;
		const changed = await editWorkflow(ctxFor(db, "finn"), {
			change: [
				{
					id: wf?.id,
					steps: [
						{ id: "build", who: { type: "program", program: "claude" } },
						{
							id: "look",
							who: { type: "person", userId: "finn" },
							event: "task.changed",
							filter: { step: "build", state: "done" },
						},
					],
				},
			],
		});
		const after = changed.ok ? changed.data[0]?.steps : [];
		expect([
			wf?.steps.map((s) => [s.id, s.filter?.step ?? null]),
			after?.map((s) => [s.id, s.who.type]),
			(await db.select().from(workflowSteps)).map((s) => s.id).sort(),
		]).toEqual([
			[
				["build", null],
				["check", "build"],
			],
			[
				["build", "program"],
				["look", "person"],
			],
			["build", "look"],
		]);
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

		let release!: () => void;
		const gate = new Promise<void>((resolve) => {
			release = resolve;
		});
		let admitted!: () => void;
		const started = new Promise<void>((resolve) => {
			admitted = resolve;
		});
		let lookups = 0;

		const eventBus = new EventBus();
		const dispose = registerFollowFire(db, eventBus, {
			searchTasks: async (_ctx, input) => {
				lookups += 1;
				admitted();
				await gate;
				return {
					ok: true as const,
					data: input.ids.map((id) => ({
						id,
						teamId: "t-dedup",
						ownerAgentId: null,
						startedBy: "person-dedup",
					})),
				};
			},
			searchThreads: async () => ({ ok: true as const, data: [] }),
			searchDocuments: async () => ({ ok: true as const, data: [] }),
		});

		try {
			const event = {
				type: "task.changed" as const,
				streamId: "task-dedup",
				timestamp: Date.now(),
				change: {
					id: "chg-dedup",
					object: "task" as const,
					objectId: "task-dedup",
					kind: "changed" as const,
					at: NOW,
					actor: "actor-dedup",
					before: { state: "accepted" },
					after: { state: "done" },
				},
			};
			eventBus.emit(event);
			await started;
			let drained = false;
			const stopping = dispose().then(() => {
				drained = true;
			});
			eventBus.emit({ ...event, change: { ...event.change, id: "chg-after-stop" } });
			await new Promise<void>((resolve) => setImmediate(resolve));
			expect(drained).toBe(false);
			expect(lookups).toBe(1);
			release();
			await stopping;
			expect(drained).toBe(true);
		} finally {
			release();
			await dispose();
		}

		const rows = await listInboxRows(db, { userId: "person-dedup" });
		expect(rows).toHaveLength(1);
	});
});

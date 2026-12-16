/**
 * A runner may only take agents assigned to its person (ownerUserId === personId)
 * or to a team the person is in (ownerUserId === null and agent.teams overlaps
 * the person's teams). Agents assigned to another person or to no one run nowhere.
 */

import { mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { composeApiApplication } from "@hyperidle/core-api";
import { bootCoreApi } from "@hyperidle/core-api/boot";
import { teams, users, userTeams } from "@hyperidle/db";
import type {
	BakedContextBundle,
	DocumentView,
	TaskView,
	ThreadView,
	UserView,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import {
	createContextAssembler,
	createWritebackProcessor,
	readAgentRunConfig,
	spacesRoot,
	startWatcher,
} from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";
import { listPendingByStream } from "@hyperidle/session-requests";
import { giveUserKey } from "@hyperidle/user";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { type AgentRunnerDeps, createAgentRunner } from "../runner/agent-runner.js";
import { createCoreDoor, type DoorResult } from "../runner/core-door.js";

const PERSON_ID = "person-assign-1";
const PERSON_KEY = "key-person-assign";
const NOW = "2026-10-01T00:00:00.000Z";

const baseAgent = {
	kind: "ai" as const,
	role: "agent",
	status: "active",
	avatarUrl: null,
	createdAt: NOW,
	agentCategory: null,
	health: null,
	discipline: null,
	what: null,
	hasKey: false,
	edges: [],
};

const agents = [
	// 1. Directly owned by this person → should be taken.
	{ ...baseAgent, id: "agent-own", name: "Own", ownerUserId: PERSON_ID, teams: [] },
	// 2. Unowned but in one of the person's teams, person is default runner → should be taken.
	{
		...baseAgent,
		id: "agent-team",
		name: "Team",
		ownerUserId: null,
		teams: [{ id: "team-1", name: "Alpha", isGlobal: false, defaultRunnerId: PERSON_ID }],
	},
	// 3. Unowned but in a different team → should NOT be taken.
	{
		...baseAgent,
		id: "agent-other",
		name: "Other",
		ownerUserId: null,
		teams: [{ id: "team-2", name: "Beta", isGlobal: false, defaultRunnerId: null }],
	},
	// 4. Unowned with no team → should NOT be taken.
	{ ...baseAgent, id: "agent-none", name: "None", ownerUserId: null, teams: [] },
	// 5. In the person's team but the person is NOT the default runner → should NOT be taken.
	//    Being a team member alone is not enough — the person must also be defaultRunnerId.
	{
		...baseAgent,
		id: "agent-team-nondefault",
		name: "Team non-default",
		ownerUserId: null,
		teams: [{ id: "team-1", name: "Alpha", isGlobal: false, defaultRunnerId: "other-runner" }],
	},
];

function buildDoor(): AgentRunnerDeps["door"] {
	return {
		call<O>(_key: string, action: string, _input: unknown): Promise<DoorResult<O>> {
			if (action === "open_user") {
				return Promise.resolve({
					ok: true,
					data: {
						user: {
							id: PERSON_ID,
							kind: "human",
							name: "Person",
							role: "admin",
							status: "active",
							avatarUrl: null,
							createdAt: NOW,
							agentCategory: null,
							ownerUserId: null,
							health: null,
							discipline: null,
							what: null,
							hasKey: true,
							teams: [{ id: "team-1", name: "Alpha", isGlobal: false, defaultRunnerId: PERSON_ID }],
							edges: [],
						},
						documentIds: [],
						follows: [],
						inbox: null,
					} as O,
				});
			}
			if (action === "search_users") {
				return Promise.resolve({ ok: true, data: agents as O });
			}
			if (action === "edit_user") {
				const { id } = _input as { id: string };
				return Promise.resolve({
					ok: true,
					data: {
						key: `key-for-${id}`,
						user: agents.find((a) => a.id === id) ?? agents[0],
						documentIds: [],
						follows: [],
						inbox: null,
					} as O,
				});
			}
			return Promise.resolve({
				ok: false,
				problems: [{ code: "not_found", message: "not found" }],
			});
		},
	};
}

async function setup(runnerDb: RunnerDb, eventBus: EventBus) {
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		door: buildDoor(),
		personKey: () => PERSON_KEY,
		subscribeInbox: (_agentId, _onNudge) => () => undefined,
	});
	return runner;
}

describe("agent runner assignment filtering", () => {
	test("takes only agents assigned to the person or in the person's teams", async ({
		runnerDb,
		eventBus,
	}) => {
		const runner = await setup(runnerDb, eventBus);
		await runner.start();

		const held = runner.heldAgentIds();

		// Own agent and team agent are taken.
		expect(held).toContain("agent-own");
		expect(held).toContain("agent-team");

		// Agent in a different team and unassigned agent are not taken.
		expect(held).not.toContain("agent-other");
		expect(held).not.toContain("agent-none");
		// In the person's team but person is NOT the default runner — also not taken.
		expect(held).not.toContain("agent-team-nondefault");

		await runner.stop();
	});
});

describe("task run assignment", () => {
	test("queues a task under its run ID and releases the key on hand-over", async ({
		runnerDb,
		eventBus,
	}) => {
		const runId = "run-own";
		const runKey = "key-for-run-own";
		const run = { ...agents[0], id: runId, name: "Claude for Person", run: true, status: "active" };
		const taskId = "task-for-run";
		let reason = "task_run";
		let taskState = "accepted";
		let nudge: (() => void) | undefined;
		const unsubscribe = vi.fn();

		const baseDoor = buildDoor();
		const door: AgentRunnerDeps["door"] = {
			call<O>(key: string, action: string, input: unknown): Promise<DoorResult<O>> {
				if (action === "search_users") {
					const { runs } = input as { runs?: boolean };
					return Promise.resolve({ ok: true, data: (runs ? [run] : []) as O });
				}
				if (action === "open_user" && key === runKey) {
					const data = {
						user: run,
						follows: [],
						documentIds: [],
						inbox: [{ id: "run-inbox", reason, objectId: taskId }],
					};
					return Promise.resolve({ ok: true, data: data as O });
				}
				if (action === "open_task" && key === runKey) {
					const data = {
						task: {
							id: taskId,
							state: taskState,
							paused: null,
							ownerAgentId: runId,
							teamId: "team-1",
							threadId: "run-thread",
						},
						ancestors: [],
					};
					return Promise.resolve({ ok: true, data: data as O });
				}
				return baseDoor.call(key, action, input);
			},
		};

		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door,
			personKey: () => PERSON_KEY,
			subscribeInbox: (_agentId, onNudge) => {
				nudge = onNudge;
				return unsubscribe;
			},
		});
		try {
			await runner.start();
			expect(runner.keyFor(runId)).toBe(runKey);
			expect(await listPendingByStream(runnerDb, `task:${taskId}`)).toMatchObject([
				{ agentId: runId, taskId },
			]);
			expect(await readAgentRunConfig(runnerDb, runId)).toMatchObject({
				harnessType: "claude-code",
			});

			run.status = "retired";
			taskState = "done";
			reason = "task_stop";
			nudge?.();
			await vi.waitFor(() => expect(runner.keyFor(runId)).toBeUndefined());
			expect(unsubscribe).toHaveBeenCalledOnce();
			expect(await listPendingByStream(runnerDb, `task:${taskId}`)).toEqual([]);
		} finally {
			await runner.stop();
		}
	});

	test("a codex run row writes harnessType codex into the run config", async ({
		runnerDb,
		eventBus,
	}) => {
		const runId = "run-codex";
		const runKey = `key-for-${runId}`;
		const taskId = "task-for-codex-run";
		const run = {
			...agents[0],
			id: runId,
			name: "Codex for Person",
			run: true,
			program: "codex",
			status: "active",
		};
		let taskState = "accepted";
		let nudge: (() => void) | undefined;
		const unsubscribe = vi.fn();
		const baseDoor = buildDoor();
		const door: AgentRunnerDeps["door"] = {
			call<O>(key: string, action: string, input: unknown): Promise<DoorResult<O>> {
				if (action === "search_users") {
					const { runs } = input as { runs?: boolean };
					return Promise.resolve({ ok: true, data: (runs ? [run] : []) as O });
				}
				if (action === "open_user" && key === runKey) {
					return Promise.resolve({
						ok: true,
						data: {
							user: run,
							follows: [],
							documentIds: [],
							inbox: [{ id: "codex-inbox", reason: "task_run", objectId: taskId }],
						} as O,
					});
				}
				if (action === "open_task" && key === runKey) {
					return Promise.resolve({
						ok: true,
						data: {
							task: {
								id: taskId,
								state: taskState,
								paused: null,
								ownerAgentId: runId,
								teamId: "team-1",
								threadId: null,
							},
							ancestors: [],
						} as O,
					});
				}
				return baseDoor.call(key, action, input);
			},
		};
		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door,
			personKey: () => PERSON_KEY,
			subscribeInbox: (_agentId, onNudge) => {
				nudge = onNudge;
				return unsubscribe;
			},
		});
		try {
			await runner.start();
			expect(runner.keyFor(runId)).toBe(runKey);
			expect(await readAgentRunConfig(runnerDb, runId)).toMatchObject({
				harnessType: "codex",
				spacePath: join(spacesRoot(), "Claude-for-Person"),
			});

			run.status = "retired";
			taskState = "done";
			nudge?.();
			await vi.waitFor(() => expect(runner.keyFor(runId)).toBeUndefined());
		} finally {
			await runner.stop();
		}
	});
});

test("a task run carries the newest handover notes the server holds for the task, in its own space", async ({
	runnerDb,
	eventBus,
}) => {
	const runId = "run-notes";
	const runKey = `key-for-${runId}`;
	const taskId = "task-with-notes";
	const team = { id: "team-1", name: "Alpha", isGlobal: false, defaultRunnerId: PERSON_ID };
	const run = { ...agents[0], id: runId, name: "Claude for Person", run: true, teams: [team] };
	const ended = (id: string, endedAt: string, handoverNotes: string | null) => ({
		id,
		agentId: "someone-before",
		taskId,
		threadId: null,
		state: "ended",
		outcome: "completed",
		attempt: 1,
		failureReason: null,
		handoverNotes,
		queuedAt: null,
		startedAt: null,
		endedAt,
	});
	const baseDoor = buildDoor();
	let notesAvailable = false;
	const readRows: unknown[] = [];
	const door: AgentRunnerDeps["door"] = {
		call<O>(key: string, action: string, input: unknown): Promise<DoorResult<O>> {
			if (action === "search_users") {
				const { runs } = input as { runs?: boolean };
				return Promise.resolve({ ok: true, data: (runs ? [run] : []) as O });
			}
			if (key !== runKey) return baseDoor.call(key, action, input);
			if (action === "search_sessions" && !notesAvailable)
				return Promise.resolve({
					ok: false,
					problems: [{ code: "unavailable", message: "Session history unavailable" }],
				});
			if (action === "edit_user" && (input as { inbox?: unknown }).inbox) readRows.push(input);
			const answers: Record<string, unknown> = {
				open_user: {
					user: run,
					follows: [],
					documentIds: [],
					inbox: [{ id: "notes-inbox", reason: "task_run", objectId: taskId }],
				},
				open_task: {
					task: {
						id: taskId,
						title: "Carry on",
						description: null,
						state: "in_progress",
						doneWhen: [],
						reasons: [],
						paused: null,
						ownerAgentId: runId,
						teamId: team.id,
						threadId: null,
					},
					ancestors: [],
				},
				search_documents: [],
				search_sessions: [
					ended("newest", "2026-10-02T10:00:00.000Z", "Tests written; wire the route next."),
				],
			};
			if (!(action in answers)) return baseDoor.call(key, action, input);
			return Promise.resolve({ ok: true, data: answers[action] as O });
		},
	};
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		door,
		personKey: () => PERSON_KEY,
		subscribeInbox: () => () => undefined,
	});
	try {
		await runner.start();
		expect(readRows).toEqual([]);
		expect(await listPendingByStream(runnerDb, `task:${taskId}`)).toEqual([]);
		notesAvailable = true;
		eventBus.emit({
			type: "agent_run_lifecycle_changed",
			streamId: `task:${taskId}`,
			requestId: "prior-request",
			sourceKind: "task",
			sourceId: taskId,
			state: "completed",
			timestamp: Date.now(),
		});
		await expect
			.poll(async () => (await listPendingByStream(runnerDb, `task:${taskId}`)).length)
			.toBe(1);
		const [pending] = await listPendingByStream(runnerDb, `task:${taskId}`);
		const { contextBundle } = JSON.parse(pending?.payloadJson ?? "{}") as {
			contextBundle?: Extract<BakedContextBundle, { kind: "task" }>;
		};
		expect(contextBundle?.handoverNotes).toBe("Tests written; wire the route next.");
		expect((await readAgentRunConfig(runnerDb, runId)).spacePath).toBe(
			join(spacesRoot(), "Claude-for-Person"),
		);
	} finally {
		await runner.stop();
	}
});

test.for([
	[
		"before a review",
		1,
		'"Ship a change", step 1 of 4 — Build it. When the work is ready, send a review with send_message and wait: Codex reviews it next. Do not hand the task over.',
	],
	["before another worker", 2, "step 3 of 4. Finishing this step hands the task to Deployer."],
	["the last step", 3, "step 4 of 4 — Deliver it. Finishing this step finishes the task."],
] as const)(
	"a workflow task's run is told its step and what comes after: %s",
	async ([, step, says], { runnerDb, eventBus }) => {
		const runId = `run-step-${step}`;
		const runKey = `key-for-${runId}`;
		const taskId = `task-step-${step}`;
		const team = { id: "team-1", name: "Alpha", isGlobal: false, defaultRunnerId: PERSON_ID };
		const run = { ...agents[0], id: runId, name: "Claude for Person", run: true, teams: [team] };
		const steps = [
			{ who: { type: "program", program: "claude" }, does: "Build it" },
			{ who: { type: "program", program: "codex" }, review: true },
			{ who: { type: "program", program: "claude" } },
			{ who: { type: "agent", agentId: "deployer" }, does: "Deliver it" },
		];
		const baseDoor = buildDoor();
		const door: AgentRunnerDeps["door"] = {
			call<O>(key: string, action: string, input: unknown): Promise<DoorResult<O>> {
				if (action === "search_users") {
					const { runs, ids } = input as { runs?: boolean; ids?: string[] };
					if (ids) return Promise.resolve({ ok: true, data: [{ name: "Deployer" }] as O });
					return Promise.resolve({ ok: true, data: (runs ? [run] : []) as O });
				}
				if (key !== runKey) return baseDoor.call(key, action, input);
				const answers: Record<string, unknown> = {
					open_user: {
						user: run,
						follows: [],
						documentIds: [],
						inbox: [{ id: `step-inbox-${step}`, reason: "task_run", objectId: taskId }],
					},
					open_task: {
						task: {
							id: taskId,
							title: "Trial dates in UTC",
							description: "Store trial end dates in UTC.",
							state: "in_progress",
							doneWhen: [],
							reasons: [],
							paused: null,
							ownerAgentId: runId,
							teamId: team.id,
							threadId: null,
							workflowId: "wf-ship",
							workflowStep: step === 1 ? 0 : step === 2 ? 2 : 3,
							workflowRound: 0,
						},
						ancestors: [],
					},
					search_workflows: [{ id: "wf-ship", name: "Ship a change", steps }],
					search_documents: [],
					search_sessions: [],
				};
				if (!(action in answers)) return baseDoor.call(key, action, input);
				return Promise.resolve({ ok: true, data: answers[action] as O });
			},
		};
		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door,
			personKey: () => PERSON_KEY,
			subscribeInbox: () => () => undefined,
		});
		try {
			await runner.start();
			await expect
				.poll(async () => (await listPendingByStream(runnerDb, `task:${taskId}`)).length)
				.toBe(1);
			const [pending] = await listPendingByStream(runnerDb, `task:${taskId}`);
			const { contextBundle } = JSON.parse(pending?.payloadJson ?? "{}") as {
				contextBundle?: Extract<BakedContextBundle, { kind: "task" }>;
			};
			expect(contextBundle?.task.description).toContain("Store trial end dates in UTC.");
			expect(contextBundle?.task.description).toContain(says);
		} finally {
			await runner.stop();
		}
	},
);

function dataFrom<T>(result: DoorResult<T>): T {
	if (!result.ok) throw new Error(JSON.stringify(result.problems));
	return result.data;
}

test("a team run receives the installed skill for its discipline", async ({
	db,
	runnerDb,
	eventBus,
}) => {
	const teamId = "skills-team";
	await db.insert(teams).values({ id: teamId, name: "Product", createdAt: NOW });
	await db.insert(users).values({
		id: PERSON_ID,
		kind: "human",
		name: "Person",
		role: "founder",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId: PERSON_ID, teamId });
	await giveUserKey(db, PERSON_ID, PERSON_KEY);

	const core = await bootCoreApi({ db, eventBus, bundledPluginsDir: resolve("plugins") });
	const sandboxPath = await mkdtemp(join(tmpdir(), "thread-run-skills-"));
	const app = composeApiApplication({
		middleware: core.middleware,
		preAuthRegistrars: [core.registerPreAuthRoutes],
		apps: [core.app],
	});
	const door = createCoreDoor((request) => Promise.resolve(app.fetch(request)), "http://test/api");
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		door,
		personKey: () => PERSON_KEY,
		subscribeInbox: () => () => undefined,
	});
	try {
		dataFrom(
			await door.call(PERSON_KEY, "edit_plugin", {
				source: { kind: "bundled", name: "discipline-skills", scope: { kind: "team", teamId } },
			}),
		);
		const { thread } = dataFrom(
			await door.call<ThreadView>(PERSON_KEY, "adjust_thread", {
				host: { kind: "team", id: teamId },
				members: [PERSON_ID],
			}),
		);
		dataFrom(
			await door.call(PERSON_KEY, "send_message", {
				threadId: thread.id,
				text: "@codex/designer look",
			}),
		);
		await runner.start();
		const [pending] = await listPendingByStream(runnerDb, `thread:${thread.id}`);
		const { contextBundle } = JSON.parse(pending?.payloadJson ?? "{}") as {
			contextBundle?: BakedContextBundle;
		};
		expect(contextBundle?.documents.map((document) => document.title)).toEqual(["designer"]);
		const assembler = createContextAssembler({ filesystems: { startWatcher } });
		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "skill-session",
			taskId: null,
			agentId: pending?.agentId ?? "",
			teamId,
			taskFree: true,
			sourceKind: "assistant",
			sourceId: thread.id,
			sourceCorrelation: null,
			...(contextBundle ? { contextBundle } : {}),
		});
		expect(await readFile(join(sandboxPath, ".agents/skills/designer/SKILL.md"), "utf8")).toContain(
			"# Designer",
		);
	} finally {
		await runner.stop();
		for (const dispose of core.disposers) dispose();
		core.disposeWebSocket();
		await rm(sandboxPath, { recursive: true, force: true });
	}
});

test("a team task run writes About edits back before and after moving the file", async ({
	db,
	runnerDb,
	eventBus,
}) => {
	const teamId = "about-team";
	const ownerId = "about-owner";
	const reviewerId = "b9bbd583-1111-4000-8000-000000000001";
	const about = "Send me a short summary when asking for review.";
	const revised = `${about}\nInclude a link to the draft.`;
	await db.insert(teams).values({ id: teamId, name: "Product", createdAt: NOW });
	await db.insert(users).values([
		{
			id: ownerId,
			kind: "human",
			name: "Owner",
			role: "founder",
			status: "active",
			createdAt: NOW,
		},
		{
			id: reviewerId,
			kind: "human",
			name: "Pat",
			role: "member",
			status: "active",
			createdAt: NOW,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: ownerId, teamId },
		{ userId: reviewerId, teamId },
	]);

	const core = await bootCoreApi({ db, eventBus });
	const sandboxPath = await mkdtemp(join(tmpdir(), "runner-about-"));
	try {
		const app = composeApiApplication({
			middleware: core.middleware,
			preAuthRegistrars: [core.registerPreAuthRoutes],
			apps: [core.app],
		});
		const door = createCoreDoor(
			(request) => Promise.resolve(app.fetch(request)),
			"http://test/api",
		);
		const ownerKey = "about-test-key";
		await giveUserKey(db, ownerId, ownerKey);

		const profile = dataFrom(
			await door.call<UserView>(ownerKey, "edit_user", { id: reviewerId, identity: about }),
		);
		const aboutId = profile.documentIds.find((document) => document.slot === "agent_file")?.id;
		if (!aboutId) throw new Error("Missing About document");
		const { thread } = dataFrom(
			await door.call<ThreadView>(ownerKey, "adjust_thread", {
				host: { kind: "team", id: teamId },
				members: [ownerId, reviewerId],
			}),
		);
		const { task } = dataFrom(
			await door.call<TaskView>(ownerKey, "edit_task", {
				teamId,
				threadId: thread.id,
				title: "Prepare a draft for Pat",
				state: "accepted",
				startRun: true,
			}),
		);
		const runId = task.ownerAgentId;
		if (!runId) throw new Error("Task has no run owner");

		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door,
			personKey: () => ownerKey,
			subscribeInbox: () => () => undefined,
		});
		try {
			await runner.start();
			const runKey = runner.keyFor(runId);
			if (!runKey) throw new Error("Runner did not take the run");
			const [pending] = await listPendingByStream(runnerDb, `task:${task.id}`);
			const { contextBundle } = JSON.parse(pending?.payloadJson ?? "{}") as {
				contextBundle?: BakedContextBundle;
			};
			expect(contextBundle?.documents).toContainEqual(
				expect.objectContaining({ id: aboutId, body: about }),
			);

			const assembler = createContextAssembler({ filesystems: { startWatcher } });
			const sessionId = "about-session";
			const { manifestPath } = await assembler.assembleAgentContext({
				sandboxPath,
				sessionId,
				taskId: task.id,
				agentId: runId,
				teamId,
				taskFree: false,
				sourceKind: "task",
				sourceId: task.id,
				sourceCorrelation: null,
				...(contextBundle ? { contextBundle } : {}),
			});
			const relativePath = "knowledge/people/About_Pat_b9bbd583.md";
			const fullPath = join(sandboxPath, relativePath);
			expect(await readFile(fullPath, "utf8")).toBe(about);

			await writeFile(fullPath, revised);
			const processor = createWritebackProcessor();
			const config: Parameters<typeof processor.process>[0] = {
				db: runnerDb,
				sandboxPath,
				sessionId,
				manifestPath,
				actor: runId,
				parent: { kind: "task", id: task.id },
				document: {
					editDocument: ({ sessionId, taskId, threadId }, input) =>
						door.call(runKey, "edit_document", input, { sessionId, taskId, threadId }),
					searchDocuments: (_caller, input) => door.call(runKey, "search_documents", input),
				},
			};
			const written = await processor.process(config, [{ type: "modify", relativePath, fullPath }]);
			expect(written).toMatchObject({ updated: 1, created: 0 });
			expect(
				dataFrom(await door.call<DocumentView>(ownerKey, "open_document", { id: aboutId })).document
					.body,
			).toBe(revised);

			const copyPath = "knowledge/Pat_copy_b9bbd583.md";
			const copyFullPath = join(sandboxPath, copyPath);
			await writeFile(copyFullPath, "A separate draft.");
			expect(
				await processor.process(config, [
					{ type: "create", relativePath: copyPath, fullPath: copyFullPath },
				]),
			).toMatchObject({ updated: 0, created: 1 });

			const renamedPath = "knowledge/Pat_b9bbd583.md";
			const renamedFullPath = join(sandboxPath, renamedPath);
			await rename(fullPath, renamedFullPath);
			expect(
				await processor.process(config, [
					{ type: "delete", relativePath, fullPath },
					{ type: "create", relativePath: renamedPath, fullPath: renamedFullPath },
				]),
			).toMatchObject({ updated: 1, created: 0, deleted: 0 });

			const finalBody = `${revised}\nSend it by Friday.`;
			await writeFile(renamedFullPath, finalBody);
			expect(
				await processor.process(config, [
					{ type: "modify", relativePath: renamedPath, fullPath: renamedFullPath },
				]),
			).toMatchObject({ updated: 1, created: 0 });
			const { document } = dataFrom(
				await door.call<DocumentView>(ownerKey, "open_document", { id: aboutId }),
			);
			expect(document).toMatchObject({
				id: aboutId,
				slot: "agent_file",
				parentKind: "agent",
				parentId: reviewerId,
				body: finalBody,
			});
		} finally {
			await runner.stop();
		}
	} finally {
		for (const dispose of core.disposers) dispose();
		core.disposeWebSocket();
		await rm(sandboxPath, { recursive: true, force: true });
	}
});

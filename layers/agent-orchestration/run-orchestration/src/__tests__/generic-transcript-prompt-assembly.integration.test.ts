/**
 * `params.transcript` reaches the `## Conversation` prompt section (every
 * harness reads it from AGENTS.md/CLAUDE.md) and
 * `SessionConfig.requiredReturnActions`: a task-free session with a calling
 * thread resolves to `["send_message"]`.
 *
 * Uses `deps.onBeforeHarnessStart`'s abort return to observe the fully
 * assembled `SessionConfig` without spawning a real harness process.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, tasks, teams, threads, users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import type { SessionConfig } from "@hyperidle/harness-protocol";
import type { RunnerDb } from "@hyperidle/runner-db";
import { queueResume, queueRun } from "@hyperidle/session-requests";
import { afterEach, describe, vi } from "vitest";
import {
	buildRunningHarnessPorts,
	expect,
	neverCalled,
	type ProvisionSessionDeps,
	type ProvisionSessionParams,
	rejectingHarnessAdapter,
	type SessionLifecyclePorts,
	test,
} from "../__testing__/test-fixtures.js";
import { createContextAssembler } from "../context.js";
import { createProvisioner } from "../provisioner.js";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

/**
 * Phase 6 calls assembleAgentContext whenever params.requestContext is set
 * (task-free durable-request path) — a no-op stub for the one scenario here
 * that sets requestContext (no-transcript regression check); every other
 * scenario omits requestContext, so the never-called guard still applies.
 */
function buildHarnessPorts(opts: { readonly allowContextAssembly?: boolean } = {}) {
	return buildRunningHarnessPorts({
		assembleAgentContext: opts.allowContextAssembly
			? vi.fn(async () => ({ itemCount: 0, durationMs: 0, manifestPath: "" }))
			: neverCalled("contextAssembly.assembleAgentContext"),
	});
}

describe("generic transcript delivery", () => {
	const sandboxDirs: string[] = [];
	afterEach(() => {
		vi.unstubAllEnvs();
		for (const dir of sandboxDirs.splice(0)) {
			fs.rmSync(dir, { recursive: true, force: true });
		}
	});

	function buildTaskHarnessPorts(): SessionLifecyclePorts {
		const base = buildHarnessPorts();
		const assembler = createContextAssembler({
			filesystems: { startWatcher: () => ({ stop: () => {} }) },
		});
		return {
			...base,
			contextAssembly: {
				...base.contextAssembly,
				assembleAgentContext: async () => ({
					itemCount: 0,
					durationMs: 0,
					manifestPath: "",
				}),
				assemblePrompt: assembler.assemblePrompt,
				writeSandboxAgentsMd: assembler.writeSandboxAgentsMd,
			},
		};
	}

	async function seedAgent(db: HyperIdleDb, id: string): Promise<void> {
		await db.insert(users).values({
			id,
			kind: "ai",
			name: "Agent",
			role: "builder",
			status: "active",
			createdAt: new Date().toISOString(),
		});
	}

	async function seedTask(db: HyperIdleDb, taskId: string): Promise<void> {
		const now = new Date().toISOString();
		const teamId = `${taskId}-team`;
		const rootTaskId = `${taskId}-bet`;
		await db.insert(teams).values({ id: teamId, name: teamId, createdAt: now });
		await db.insert(threads).values({
			id: `thr-${rootTaskId}`,
			hostKind: "team",
			hostId: teamId,
			initiatorId: "system:propagation",
			participants: "[]",
			lastActiveAt: now,
			createdAt: now,
		});
		await db.insert(tasks).values({
			id: rootTaskId,
			threadId: `thr-${rootTaskId}`,
			parentTaskId: null,
			teamId: teamId,
			title: "Generic transcript test bet",
			description: "Generic transcript test bet",
			state: "in_progress",
			createdAt: now,
			updatedAt: now,
		});
		await db.insert(threads).values({
			id: `thr-${taskId}`,
			hostKind: "team",
			hostId: teamId,
			initiatorId: "system:propagation",
			participants: "[]",
			lastActiveAt: now,
			createdAt: now,
		});
		await db.insert(tasks).values({
			id: taskId,
			threadId: `thr-${taskId}`,
			parentTaskId: rootTaskId,
			teamId,
			title: "Generic transcript test task",
			state: "accepted",
			createdAt: now,
			updatedAt: now,
		});
	}

	function buildDeps(
		runnerDb: RunnerDb,
		captured: { sessionConfig?: SessionConfig; sandboxPath?: string },
	): ProvisionSessionDeps {
		return {
			db: runnerDb,
			eventBus: new EventBus(),
			adapterPool: {
				select: () => ({
					id: "fake-adapter",
					adapter: rejectingHarnessAdapter("must not be called — onBeforeHarnessStart aborts"),
					meta: {
						name: "Fake",
						type: undefined,
						modelProviders: [],
						maxConcurrent: 5,
					},
				}),
				release: () => undefined,
				describeSelectFailure: () => "test pool selected nothing",
				isAtCapacity: () => false,
			},
			onBeforeHarnessStart: (ctx) => {
				captured.sessionConfig = ctx.sessionConfig;
				captured.sandboxPath = ctx.sandboxPath;
				return "abort";
			},
		};
	}

	function baseParams(agentId: string): ProvisionSessionParams {
		return {
			taskId: null,
			agentId,
			productId: "task-free",
			agentConfig: {
				kind: "ai",
				status: "active",
				role: "builder",
				teamId: null,
			},
		} as ProvisionSessionParams;
	}

	// @lore: the `## Conversation` prompt section is the transcript's only delivery — a CLI harness never reads `SessionConfig.messages`.
	test("a session with a baked transcript + calling thread + no task gets ## Conversation and requiredReturnActions:['send_message']", async ({
		db,
		runnerDb,
	}) => {
		await seedAgent(db, "agent-transcript-1");
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "au27-transcript-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

		const ports = buildHarnessPorts();
		const provisioner = createProvisioner(ports);
		const captured: { sessionConfig?: SessionConfig } = {};
		const deps = buildDeps(runnerDb, captured);

		const params: ProvisionSessionParams = {
			...baseParams("agent-transcript-1"),
			callingThreadId: "thread-transcript-1",
			transcript: [
				{ role: "user", content: "What's the status of the launch?" },
				{ role: "assistant", content: "On track for Friday." },
			],
		} as ProvisionSessionParams;

		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		expect(captured.sessionConfig).toBeDefined();
		const prompt = captured.sessionConfig?.assembledPrompt ?? "";
		expect(prompt).toContain("## Conversation");
		expect(prompt).toContain("What's the status of the launch?");
		expect(prompt).toContain("On track for Friday.");
		expect(prompt).toContain("call `send_message`");
		expect(prompt).not.toContain("Correlation:");

		expect(captured.sessionConfig?.requiredReturnActions).toEqual(["send_message"]);
	});

	test("a task_run session (has a taskId) with a transcript must hand its task over: requiredReturnActions:['edit_task']", async ({
		db,
		runnerDb,
	}) => {
		await seedAgent(db, "agent-transcript-2");
		await seedTask(db, "task-transcript-2");
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "au27-transcript-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

		const ports = buildHarnessPorts({ allowContextAssembly: true });
		const provisioner = createProvisioner(ports);
		const captured: { sessionConfig?: SessionConfig } = {};
		const deps = buildDeps(runnerDb, captured);

		const params: ProvisionSessionParams = {
			...baseParams("agent-transcript-2"),
			taskId: "task-transcript-2",
			callingThreadId: "thread-transcript-2",
			transcript: [{ role: "user", content: "Any updates?" }],
		} as ProvisionSessionParams;

		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		expect(captured.sessionConfig?.requiredReturnActions).toEqual(["edit_task"]);
	});

	test("a session with no transcript renders the original Correlation line, unchanged (no regression)", async ({
		db,
		runnerDb,
	}) => {
		await seedAgent(db, "agent-transcript-3");
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "au27-transcript-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

		const ports = buildHarnessPorts({ allowContextAssembly: true });
		const provisioner = createProvisioner(ports);
		const captured: { sessionConfig?: SessionConfig } = {};
		const deps = buildDeps(runnerDb, captured);

		const params: ProvisionSessionParams = {
			...baseParams("agent-transcript-3"),
			callingThreadId: "thread-no-transcript",
			requestContext: {
				requestId: "req-transcript-3",
				sourceKind: "task",
				sourceId: "task-transcript-3",
				sourceCorrelation: { taskId: "task-transcript-3", teamId: "team-transcript-3" },
			},
		} as ProvisionSessionParams;

		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		const prompt = captured.sessionConfig?.assembledPrompt ?? "";
		expect(prompt).toContain("Correlation:");
		expect(prompt).not.toContain("## Conversation");
	});

	/**
	 * A gated agent has to be told, once, that some actions need a person and how
	 * to ask — because the deny message deliberately will not tell it.
	 *
	 * @lore: a gate's deny message states only that a rule blocked the call — an imperative there reads as a suspected injection.
	 */
	test("every session is told in its prompt that some work needs a person", async ({
		db,
		runnerDb,
	}) => {
		await seedAgent(db, "agent-gated-1");
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "ba2-gate-prompt-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

		const provisioner = createProvisioner(buildHarnessPorts());
		const captured: { sessionConfig?: SessionConfig } = {};
		const deps = buildDeps(runnerDb, captured);
		const params: ProvisionSessionParams = {
			...baseParams("agent-gated-1"),
			callingThreadId: "thread-gated-1",
		} as ProvisionSessionParams;

		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		const prompt = captured.sessionConfig?.assembledPrompt ?? "";
		expect(prompt).toContain("## When work needs a person");
		expect(prompt, "the agent must be told HOW to ask").toContain(
			"calling `send_message` with a `review`",
		);
		// Nothing intercepts, so the agent has to know the judgement is its own.
		// Text written for a gate would have it waiting for a refusal that never
		// comes.
		expect(prompt, "the agent elects to ask; nothing stops it").toContain("Nothing here stops you");
		expect(prompt, "a decline must not read as the task being refused").toContain(
			"turns down the approach you proposed, not the task",
		);
	});

	test.for(["fresh", "native resume", "fresh fallback"] as const)(
		"a durable task delivers workspace context at %s",
		async (mode, { db, runnerDb }) => {
			await seedAgent(db, "agent-instruction-1");
			await seedTask(db, "task-instruction-1");
			const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "ba10-instruction-"));
			sandboxDirs.push(sandboxPath);
			vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

			const captured: { sessionConfig?: SessionConfig; sandboxPath?: string } = {};
			const base = buildDeps(runnerDb, captured);
			let delivered = "";
			const stop = new Error("captured harness input");
			const startSession = vi.fn(async (config: SessionConfig) => {
				delivered = mode === "fresh" ? (config.assembledPrompt ?? "") : (config.instruction ?? "");
				throw stop;
			});
			const resumeSession = vi.fn(async (_id: string, instruction: string) => {
				delivered = instruction;
				throw stop;
			});
			const deps: ProvisionSessionDeps = {
				...base,
				onBeforeHarnessStart: (ctx) => {
					base.onBeforeHarnessStart?.(ctx);
				},
				adapterPool: {
					...base.adapterPool,
					select: () => ({
						id: "trial-adapter",
						meta: { name: "Trial", type: undefined, modelProviders: [], maxConcurrent: 5 },
						adapter: {
							...rejectingHarnessAdapter(),
							startSession,
							...(mode === "native resume" ? { resumeSession } : {}),
						},
					}),
				},
			};

			// The durable shape: a requestContext IS present, which is the production
			// path and precisely the case that used to fall through to a task-free prompt.
			const params = {
				...baseParams("agent-instruction-1"),
				taskId: "task-instruction-1",
				transcript: [
					{
						role: "user",
						content:
							"Tess (@tess, person) → Builder (@builder, agent) answered questionnaire q1: When? Answer: Day 7",
					},
					{
						role: "user",
						content:
							"Tess (@tess, person) → Builder (@builder, agent) gave a verdict on review r2: reject — Show the first charge.",
					},
				],
				...(mode === "fresh"
					? {}
					: {
							resume: {
								sessionId: "previous",
								harnessSessionId: "native",
								threadId: "thread-trial",
								agentId: "agent-instruction-1",
								decision: "decline" as const,
								note: "Show the first charge.",
							},
						}),
				contextBundle: {
					kind: "task",
					task: {
						id: "task-instruction-1",
						title: "Write the trial reminder email",
						description: "Draft the reminder for monthly trial customers.",
						state: "in_progress",
						doneWhen: [
							{
								id: "d1",
								what: "State the date and amount of the first charge",
								by: "review",
								state: "open",
								how: null,
							},
						],
						reasons: [
							{
								id: "r1",
								kind: "decision",
								what: "Keep the first charge visible",
								state: "made",
								why: "Customers need to know when their trial becomes paid",
							},
						],
					},
					ancestors: [],
					agent: { id: "agent-instruction-1", name: "Builder", role: "builder" },
					team: { id: "team-1", name: "Team" },
					documents: [],
					handoverNotes: "Use the trial email draft in the shared folder.",
				},
				requestContext: {
					requestId: "req-1",
					sourceKind: "task",
					sourceId: "task-instruction-1",
					sourceCorrelation: { taskId: "task-instruction-1", teamId: "team-1" },
				},
			} satisfies ProvisionSessionParams;

			const transcript = [
				...params.transcript.map(({ content }) => ({
					senderId: "tess",
					senderName: "Tess",
					senderIsAgent: false,
					type: "plain",
					payload: JSON.stringify({ text: content }),
				})),
				{
					senderId: "scout",
					senderName: "Scout",
					senderIsAgent: true,
					type: "plain",
					payload: JSON.stringify({ text: "Check pricing doc [refs: document:doc-pricing]" }),
				},
			];
			const taskNotes = "Keep the reminder under three sentences.";
			const taskReferences = ["source document: doc-pricing", "attachment document: doc-copy"];
			const request = params.resume
				? await queueResume(runnerDb, {
						reviewMessageId: "r2",
						idempotencyKey: "review-r2",
						resume: { ...params.resume, taskId: params.taskId, agentConfig: params.agentConfig },
						transcript,
						contextBundle: params.contextBundle,
						taskNotes,
						taskReferences,
					})
				: await queueRun(
						runnerDb,
						{
							defaultAgentId: params.agentId,
							sourceKind: "task",
							sourceId: params.taskId,
							streamId: `task:${params.taskId}`,
							teamId: params.contextBundle.team.id,
							taskId: params.taskId,
							sourceCorrelation: params.requestContext.sourceCorrelation,
							agentConfig: params.agentConfig,
							transcript,
							contextBundle: params.contextBundle,
							taskNotes,
							taskReferences,
						},
						"trial-start",
					);
			await expect(
				runSession(
					{
						db: runnerDb,
						runtime: deps,
						ports: { ...buildTestPorts(), sessionProvisioner: undefined },
						composition: {
							context: { filesystems: { startWatcher: () => ({ stop: () => {} }) } },
							provisioner: buildTaskHarnessPorts(),
						},
					},
					{ mode: "durable", request },
				),
			).rejects.toBe(stop);

			expect(resumeSession).toHaveBeenCalledTimes(mode === "native resume" ? 1 : 0);
			expect(startSession).toHaveBeenCalledTimes(mode === "native resume" ? 0 : 1);
			expect(delivered).toContain("questionnaire q1: When? Answer: Day 7");
			expect(delivered).toContain("verdict on review r2: reject — Show the first charge.");
			expect(delivered).toContain("Tess (@tess, person) → Builder (@builder, agent)");
			expect(delivered).not.toContain("Tess (@tess, person): Tess (@tess, person)");
			expect(delivered).toContain(
				"Scout (@scout, agent): Check pricing doc [refs: document:doc-pricing]",
			);
			expect(delivered).toContain("State the date and amount of the first charge");
			expect(delivered).toContain("Customers need to know when their trial becomes paid");
			expect(delivered).toContain("Use the trial email draft in the shared folder.");
			expect(delivered).toContain("Keep the reminder under three sentences.");
			expect(delivered).toContain("source document: doc-pricing");

			for (const filename of ["AGENTS.md", "CLAUDE.md"]) {
				const prompt = fs.readFileSync(path.join(captured.sandboxPath ?? "", filename), "utf8");
				expect.soft(prompt).toContain("State the date and amount of the first charge");
				expect.soft(prompt).toContain("Use the trial email draft in the shared folder.");
				expect.soft(prompt).toContain("Keep the reminder under three sentences.");
				expect.soft(prompt).toContain("source document: doc-pricing");
				expect
					.soft(prompt)
					.toContain(
						"[made] Decision: Keep the first charge visible — Customers need to know when their trial becomes paid",
					);
				expect.soft(prompt).toContain("## Workspace");
				expect.soft(prompt).toContain("work/` -- Your working area");
			}
			const instruction = captured.sessionConfig?.instruction ?? "";
			expect(instruction, "the agent must be told the task's title").toContain(
				"Write the trial reminder email",
			);
			expect(instruction, "and what the task actually asks for").toContain(
				"Draft the reminder for monthly trial customers.",
			);
			expect(instruction, "and the task's own completion criteria").toContain(
				"State the date and amount of the first charge",
			);
			expect(instruction, "and the task's own decisions/reasons").toContain(
				"Customers need to know when their trial becomes paid",
			);
			expect(instruction, "and explicit task references").toContain("source document: doc-pricing");
			expect(instruction, "raw correlation JSON is not an instruction").not.toContain(
				"sourceCorrelation",
			);
		},
	);

	test("native resume refreshes task context while preserving existing work/ artifacts and bounds oversized inputs", async ({
		db,
		runnerDb,
	}) => {
		await seedAgent(db, "agent-resume-work");
		await seedTask(db, "task-resume-work");
		const spacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "ba10-resume-work-"));
		const resumeSandbox = path.join(spacesDir, "existing-sandbox");
		fs.mkdirSync(path.join(resumeSandbox, "work/artifacts"), { recursive: true });
		fs.writeFileSync(path.join(resumeSandbox, "work/artifacts/draft.md"), "in-progress draft");
		fs.writeFileSync(path.join(resumeSandbox, "work/task-notes.md"), "current session notes");
		sandboxDirs.push(spacesDir);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", spacesDir);

		let delivered = "";
		const stop = new Error("captured resume");
		const resumeSession = vi.fn(async (_id: string, instruction: string) => {
			delivered = instruction;
			throw stop;
		});
		const base = buildDeps(runnerDb, {});
		const deps: ProvisionSessionDeps = {
			...base,
			onBeforeHarnessStart: undefined,
			adapterPool: {
				...base.adapterPool,
				select: () => ({
					id: "resume-adapter",
					meta: { name: "Resume", type: undefined, modelProviders: [], maxConcurrent: 5 },
					adapter: { ...rejectingHarnessAdapter(), resumeSession },
				}),
			},
		};
		const request = await queueResume(runnerDb, {
			reviewMessageId: "r-big",
			idempotencyKey: "review-r-big",
			resume: {
				sessionId: "prev",
				harnessSessionId: "native-prev",
				sandboxPath: resumeSandbox,
				threadId: "thread-big",
				agentId: "agent-resume-work",
				taskId: "task-resume-work",
				decision: "decline",
				note: "Clarify charge date.",
				agentConfig: baseParams("agent-resume-work").agentConfig,
			},
			taskNotes: "n".repeat(10_000),
			contextBundle: {
				kind: "task",
				task: {
					id: "task-resume-work",
					title: "Oversized task",
					description: "d".repeat(30_000),
					state: "in_progress",
					doneWhen: [
						{
							id: "d1",
							what: "Name the exact billing date",
							by: "review",
							state: "open",
							how: null,
						},
					],
					reasons: [],
				},
				ancestors: [],
				agent: { id: "agent-resume-work", name: "Builder", role: "builder" },
				team: { id: "team-1", name: "Team" },
				documents: [],
				handoverNotes: "old ended-session notes",
			},
		});
		const { contextAssembly: _unused, ...provisionerPorts } = buildTaskHarnessPorts();
		await expect(
			runSession(
				{
					db: runnerDb,
					runtime: deps,
					ports: { ...buildTestPorts(), sessionProvisioner: undefined },
					composition: {
						context: { filesystems: { startWatcher: () => ({ stop: () => {} }) } },
						provisioner: provisionerPorts,
					},
				},
				{ mode: "durable", request },
			),
		).rejects.toBe(stop);

		expect(fs.readFileSync(path.join(resumeSandbox, "work/artifacts/draft.md"), "utf8")).toBe(
			"in-progress draft",
		);
		expect(fs.readFileSync(path.join(resumeSandbox, "work/task-notes.md"), "utf8")).toBe(
			"current session notes",
		);
		expect(delivered).toContain("Clarify charge date.");
		expect(delivered).toContain("Name the exact billing date");
		expect(delivered.length).toBeLessThanOrEqual(18_000);
	});

	test("the instruction is delivered whole, not truncated", async ({ db, runnerDb }) => {
		await seedAgent(db, "agent-instruction-2");
		await seedTask(db, "task-instruction-2");
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "ba10-instruction-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);

		const longDescription = `Step one: ${"x".repeat(400)}. Step two: finish.`;

		const provisioner = createProvisioner(buildTaskHarnessPorts());
		const captured: { sessionConfig?: SessionConfig } = {};
		const deps = buildDeps(runnerDb, captured);
		const params = {
			...baseParams("agent-instruction-2"),
			taskId: "task-instruction-2",
			contextBundle: {
				kind: "task",
				task: {
					id: "task-instruction-2",
					title: "A task with a long description",
					description: longDescription,
					state: "in_progress",
					doneWhen: [],
					reasons: [],
				},
				ancestors: [],
				agent: { id: "agent-instruction-2", name: "Builder", role: "builder" },
				team: { id: "team-1", name: "Team" },
				documents: [],
				handoverNotes: null,
			},
			requestContext: {
				requestId: "req-2",
				sourceKind: "task",
				sourceId: "task-instruction-2",
				sourceCorrelation: { taskId: "task-instruction-2", teamId: "team-1" },
			},
		} satisfies ProvisionSessionParams;

		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		const instruction = captured.sessionConfig?.instruction ?? "";
		expect(instruction, "the end of the instruction must survive").toContain("Step two: finish.");
		expect(instruction.length).toBeGreaterThan(200);
	});
});

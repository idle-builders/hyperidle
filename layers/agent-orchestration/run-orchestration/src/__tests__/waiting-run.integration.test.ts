/**
 * A run that asks (a review) waits in the same session: the person's answer goes into it and the
 * run carries on to its hand-over. If the process dies while waiting, the answer queues a resume of
 * the same harness conversation instead. A run on a task ends only by handing it over.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, tasks, teams, threads, users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import type { HarnessEvent, SessionConfig } from "@hyperidle/harness-protocol";
import { createReturnEnforcement } from "@hyperidle/harness-registry";
import { sessions } from "@hyperidle/runner-db";
import { sessionRunRegistry } from "@hyperidle/session-requests";
import { eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import {
	buildRunningHarnessPorts,
	expect,
	type ProvisionSessionDeps,
	type ProvisionSessionParams,
	test,
} from "../__testing__/test-fixtures.js";
import { createProvisioner } from "../provisioner.js";
import { recordReviewSession, recordReviewVerdict } from "../review-sessions.js";

/** A harness that asks for a review, then holds at turn end for as long as the run waits. */
function askingHarness() {
	let config: SessionConfig | undefined;
	let wake: (() => void) | undefined;
	let dead = false;
	const state = {
		held: false,
		delivered: [] as string[],
		waitingDuringDelivery: undefined as boolean | undefined,
	};
	const adapter = {
		startSession: async (c: SessionConfig) => {
			config = c;
			return { sessionId: c.sessionId };
		},
		streamEvents: () => ({
			async *[Symbol.asyncIterator](): AsyncGenerator<HarnessEvent> {
				yield {
					type: "tool_call",
					toolName: "mcp__hyperidle__send_message",
					args: { review: { title: "Ship it?" } },
				};
				// Turn end: a waiting run keeps the process until the answer starts the next turn.
				if (config?.holdOpen?.()) {
					state.held = true;
					await new Promise<void>((resolve) => {
						wake = resolve;
					});
					state.held = false;
				}
				if (dead || !state.delivered.length) return;
				yield { type: "tool_call", toolName: "send_message", args: { text: "Shipped." } };
			},
		}),
		deliver: async (_handle: unknown, text: string, onDispatch?: () => void) => {
			onDispatch?.();
			state.waitingDuringDelivery = config?.holdOpen?.();
			state.delivered.push(text);
			wake?.();
			return "delivered" as const;
		},
		stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
		getNativeSessionId: () => "native-conversation-1",
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
	return {
		adapter,
		state,
		/** The process dies while waiting: its stream ends. */
		die() {
			dead = true;
			wake?.();
		},
	};
}

async function until(check: () => boolean): Promise<void> {
	for (let i = 0; i < 200 && !check(); i++) await new Promise((r) => setTimeout(r, 10));
	if (!check()) throw new Error("condition never held");
}

describe("a run waits on its review", () => {
	const dirs: string[] = [];
	afterEach(() => {
		vi.unstubAllEnvs();
		for (const dir of dirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
	});

	async function startAskingRun(
		db: HyperIdleDb,
		runnerDb: ProvisionSessionDeps["db"],
		refused = false,
		stopError?: Error,
	) {
		await db.insert(users).values({
			id: "run-asks",
			kind: "ai",
			name: "Claude for Anna",
			role: "agent",
			status: "active",
			createdAt: new Date().toISOString(),
		});
		const space = fs.mkdtempSync(path.join(os.tmpdir(), "waiting-run-"));
		dirs.push(space);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", space);

		const enforcement = createReturnEnforcement();
		const closeBridge = vi.fn(async () => undefined);
		const ports = buildRunningHarnessPorts({
			...(stopError
				? {
						openMcpBridge: async () => ({ token: "run-token", url: "http://localhost/mcp" }),
						closeMcpBridge: closeBridge,
					}
				: {}),
			createReturnGate: (required, taskId, agentId) =>
				enforcement.createGate(required, taskId, agentId),
			...(refused
				? {
						buildToolRegistry: () => ({
							invoke: async () => ({
								success: false as const,
								error: "Review refused",
								code: "refused",
							}),
						}),
					}
				: {}),
			evaluateReturn: (gate, reason) =>
				enforcement.evaluate(gate as Parameters<typeof enforcement.evaluate>[0], reason),
		});
		ports.sessionRequests.registerSessionRun = (id, entry) =>
			sessionRunRegistry.register(id, entry as Parameters<typeof sessionRunRegistry.register>[1]);
		ports.sessionRequests.deregisterSessionRun = (id) => sessionRunRegistry.deregister(id);

		const eventBus = new EventBus();
		const notReturned: unknown[] = [];
		eventBus.on("session_not_returned", (e) => {
			notReturned.push(e);
		});
		const harness = askingHarness();
		if (stopError) {
			harness.adapter.stopSession = async () => {
				harness.die();
				throw stopError;
			};
		}
		const deps: ProvisionSessionDeps = {
			db: runnerDb,
			eventBus,
			adapterPool: {
				select: () => ({
					id: "asking",
					adapter: harness.adapter,
					meta: { name: "Asking", type: undefined, modelProviders: [], maxConcurrent: 5 },
				}),
				release: () => undefined,
				describeSelectFailure: () => "none",
				isAtCapacity: () => false,
			},
		};
		const params = {
			taskId: null,
			agentId: "run-asks",
			productId: "task-free",
			agentConfig: { kind: "ai", status: "active", role: "agent", teamId: null },
			callingThreadId: "thread-asks",
		} as ProvisionSessionParams;
		const provisioner = createProvisioner(ports);
		const admitted = await provisioner.admit(deps, params);
		const finished = provisioner.run(deps, params, admitted);
		if (!refused) {
			await until(() => harness.state.held);
			await recordReviewSession(
				runnerDb,
				{ reviewMessageId: "review-1", sessionId: admitted.sessionId },
				new Date().toISOString(),
			);
		}
		return { harness, finished, notReturned, sessionId: admitted.sessionId, closeBridge };
	}

	test("a stop that ends the stream and throws still closes the bridge", async ({
		db,
		runnerDb,
	}) => {
		const error = new Error("adapter stop failed");
		const run = await startAskingRun(db, runnerDb, false, error);
		try {
			await Promise.all([
				expect(run.finished).rejects.toThrow(error),
				expect(sessionRunRegistry.abort(run.sessionId, "stop")).rejects.toThrow(error),
			]);
			expect(run.closeBridge).toHaveBeenCalledWith(undefined, "run-token");
		} finally {
			sessionRunRegistry.deregister(run.sessionId);
		}
	});

	test("the answer goes into the still-open session and the run carries on", async ({
		db,
		runnerDb,
	}) => {
		const run = await startAskingRun(db, runnerDb);
		const [whileWaiting] = await runnerDb
			.select()
			.from(sessions)
			.where(eq(sessions.id, run.sessionId));
		expect(whileWaiting?.state).toBe("active");

		const enqueue = vi.fn(async () => undefined);
		const outcome = await recordReviewVerdict(
			runnerDb,
			{ reviewMessageId: "review-1", decision: "approve", threadId: "thread-asks" },
			enqueue,
			(id, text) => sessionRunRegistry.deliverToSession(id, text),
		);

		expect(outcome.status).toBe("queued");
		expect(enqueue).not.toHaveBeenCalled();
		expect(run.harness.state.delivered).toHaveLength(1);
		expect(run.harness.state.waitingDuringDelivery).toBe(false);
		const result = await run.finished;
		expect(result.returnVerdict).toBe("returned");
		expect(run.notReturned).toHaveLength(0);
	});

	test("a refused review leaves the run able to end", async ({ db, runnerDb }) => {
		const run = await startAskingRun(db, runnerDb, true);
		let result: Awaited<typeof run.finished> | undefined;
		void run.finished.then((finished) => {
			result = finished;
		});
		await until(() => result !== undefined || run.harness.state.held);
		if (run.harness.state.held) run.harness.die();
		await run.finished;
		expect(result?.returnVerdict).toBe("not_returned");
	});

	test("a process that died while waiting is resumed by its harness id", async ({
		db,
		runnerDb,
	}) => {
		const run = await startAskingRun(db, runnerDb);
		await runnerDb
			.update(sessions)
			.set({ taskId: "original-task" })
			.where(eq(sessions.id, run.sessionId));
		run.harness.die();
		const result = await run.finished;
		expect(result.returnVerdict).toBe("returned");
		expect(run.notReturned).toHaveLength(0);

		const enqueue = vi.fn(async () => undefined);
		const outcome = await recordReviewVerdict(
			runnerDb,
			{ reviewMessageId: "review-1", decision: "approve", threadId: "thread-asks" },
			enqueue,
			(id, text) => sessionRunRegistry.deliverToSession(id, text),
		);

		expect(outcome.status).toBe("queued");
		expect(enqueue).toHaveBeenCalledWith(
			expect.objectContaining({
				resume: expect.objectContaining({
					sessionId: run.sessionId,
					harnessSessionId: "native-conversation-1",
					agentId: "run-asks",
					taskId: "original-task",
				}),
			}),
		);
	});

	for (const [name, call, verdict] of [
		[
			"a plain message does not end it",
			{ toolName: "send_message", args: { text: "Did it." } },
			"not_returned",
		],
		[
			"done hands it over",
			{ toolName: "edit_task", args: { id: "task-owned", state: "done" } },
			"returned",
		],
		[
			"a new owner hands it over",
			{ toolName: "edit_task", args: { id: "task-owned", ownerAgentId: "next" } },
			"returned",
		],
	] as const) {
		test(`a run on a task: ${name}`, async ({ db, runnerDb }) => {
			const now = new Date().toISOString();
			await db.insert(users).values({
				id: "run-owns",
				kind: "ai",
				name: "Claude for Anna",
				role: "agent",
				status: "active",
				createdAt: now,
			});
			await db.insert(teams).values({ id: "team-owned", name: "Team", createdAt: now });
			await db.insert(threads).values({
				id: "thr-owned",
				hostKind: "team",
				hostId: "team-owned",
				initiatorId: "run-owns",
				participants: "[]",
				lastActiveAt: now,
				createdAt: now,
			});
			await db.insert(tasks).values({
				id: "task-owned",
				threadId: "thr-owned",
				teamId: "team-owned",
				title: "Owned",
				state: "in_progress",
				ownerAgentId: "run-owns",
				createdAt: now,
				updatedAt: now,
			});
			const space = fs.mkdtempSync(path.join(os.tmpdir(), "run-owns-"));
			dirs.push(space);
			vi.stubEnv("HYPERIDLE_SPACES_DIR", space);
			const enforcement = createReturnEnforcement();
			const ports = buildRunningHarnessPorts({
				createReturnGate: (required, taskId, agentId) =>
					enforcement.createGate(required, taskId, agentId),
				evaluateReturn: (gate, reason) =>
					enforcement.evaluate(gate as Parameters<typeof enforcement.evaluate>[0], reason),
				assembleAgentContext: vi.fn(async () => ({
					itemCount: 0,
					durationMs: 0,
					manifestPath: "",
				})),
			});
			const deps: ProvisionSessionDeps = {
				db: runnerDb,
				eventBus: new EventBus(),
				adapterPool: {
					select: () => ({
						id: "scripted",
						adapter: {
							startSession: async (c: SessionConfig) => ({ sessionId: c.sessionId }),
							streamEvents: () => ({
								async *[Symbol.asyncIterator](): AsyncGenerator<HarnessEvent> {
									yield { type: "tool_call", ...call };
								},
							}),
							stopSession: async () => ({
								outcome: "completed" as const,
								tokenUsage: { byTier: {} },
							}),
							getCapabilities: () => ({
								preCompactionTrigger: false,
								subAgents: false,
								modelProviders: [],
								mcpSupport: false,
								returnEnforcement: "none" as const,
							}),
						},
						meta: { name: "Scripted", type: undefined, modelProviders: [], maxConcurrent: 5 },
					}),
					release: () => undefined,
					describeSelectFailure: () => "none",
					isAtCapacity: () => false,
				},
			};
			const params = {
				taskId: "task-owned",
				agentId: "run-owns",
				productId: "task-free",
				callingThreadId: "thr-owned",
				agentConfig: { kind: "ai", status: "active", role: "agent", teamId: null, name: "Run" },
			} as ProvisionSessionParams;
			const provisioner = createProvisioner(ports);

			const result = await provisioner.run(deps, params, await provisioner.admit(deps, params));

			expect(result.returnVerdict).toBe(verdict);
		});
	}
});

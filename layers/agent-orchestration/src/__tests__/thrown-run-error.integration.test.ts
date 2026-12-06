/**
 * Thrown runSession error must still emit session_ended.
 *
 * When runSession throws in the admit-completion detached path, crashSession
 * may CAS-fail (session was already ended by the provisioner). The fallback
 * emit in the .catch block must fire so the retry/give-up handler in
 * start-runtime.ts can act — otherwise the server session stays stuck in
 * "queued" forever.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { SessionEndedEvent } from "@hyperidle/event-bus";
import { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests } from "@hyperidle/runner-db";
import { afterEach, beforeEach, describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
} from "../services/run-orchestration-composition.js";

const AGENT_ID = "agent-thrown-run";
const TASK_ID = "task-thrown-run";
const REQUEST_ID = "request-thrown-run";
const NOW = "2026-12-06T10:00:00.000Z";

const sandboxDirs: string[] = [];
beforeEach(() => {
	const spacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "hi-spaces-thrown-run-"));
	sandboxDirs.push(spacesDir);
	vi.stubEnv("HYPERIDLE_SPACES_DIR", spacesDir);
});
afterEach(() => {
	vi.unstubAllEnvs();
	for (const dir of sandboxDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function buildComposition() {
	return buildRunOrchestrationComposition({
		harnessRuntime: {
			enforcementRegistry: {
				register: vi.fn(),
				get: vi.fn(),
				incrementForce: vi.fn(),
				unregister: vi.fn(),
			},
			createReturnGate: vi.fn(() => ({ observe: () => {}, returned: false })),
			evaluateReturn: vi.fn(() => "returned"),
			provisionReturnHook: vi.fn(async () => {}),
			writeCliMcpConfig: vi.fn(),
			writePluginStdioMcpEntries: vi.fn(),
			openMcpBridge: vi.fn(async () => ({ token: "t", url: "u" })),
			closeMcpBridge: vi.fn(async () => {}),
		} as never,
		returnStatusTool: { forRegistry: vi.fn(() => ({ name: "return_status" })) } as never,
	});
}

function buildProvisionDeps(
	runnerDb: ProvisionSessionDeps["db"],
	eventBus: EventBus,
): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "fake-adapter",
				adapter: {
					startSession: async (c: { sessionId: string }) => ({ sessionId: c.sessionId }),
					streamEvents: () => ({ async *[Symbol.asyncIterator]() {} }),
					stopSession: async () => ({ outcome: "completed" as const, tokenUsage: { byTier: {} } }),
					getCapabilities: () => ({
						preCompactionTrigger: false,
						subAgents: false,
						modelProviders: [],
						mcpSupport: false,
						returnEnforcement: "none" as const,
					}),
				},
				meta: { name: "Fake", modelProviders: [], maxConcurrent: 5 },
			}),
			release: () => {},
			describeSelectFailure: () => "test pool selected nothing",
		},
		workspace: {
			spawn: async () => {
				const dir = fs.mkdtempSync(path.join(os.tmpdir(), "thrown-run-"));
				sandboxDirs.push(dir);
				return { sandboxId: path.basename(dir), path: dir };
			},
			exec: async () => ({ stdout: "", stderr: "", exitCode: 0 }),
			adopt: async (dir: string) => ({ sandboxId: "sb-adopted", path: dir }),
			destroy: async () => {},
		},
	} as unknown as ProvisionSessionDeps;
}

describe("thrown runSession error", () => {
	test("session_ended emitted with requestId when runSession throws in admit path", async ({
		runnerDb,
	}) => {
		await runnerDb.insert(agentSessionRequests).values({
			id: REQUEST_ID,
			sourceKind: "task",
			sourceId: TASK_ID,
			streamId: `task:${TASK_ID}`,
			agentId: AGENT_ID,
			idempotencyKey: REQUEST_ID,
			sourceCorrelationJson: JSON.stringify({ taskId: TASK_ID, teamId: "team-thrown" }),
			payloadJson: null,
			promptMode: "task",
			status: "pending",
			createdAt: NOW,
			updatedAt: NOW,
		});

		const eventBus = new EventBus();
		const capturedEnded: SessionEndedEvent[] = [];
		eventBus.on("session_ended", (e) => capturedEnded.push(e));

		const composition = buildComposition();
		const base = composition.runtimeDeps(runnerDb, eventBus);
		if (!base.ports) throw new Error("base ports not set");

		// Fake provisioner: admitSession returns a sessionId that has no sessions row
		// (simulating the case where the provisioner ended the session before throwing),
		// then runSession throws so the .catch path fires.
		const fakeProvisioner = {
			admitSession: async (_deps: unknown, _bundle: unknown) => ({
				sessionId: "fake-session-not-in-db",
				sessionContext: { taskId: null as string | null },
			}),
			runSession: async (): Promise<never> => {
				throw new Error("provisioner blew up after session already ended");
			},
		};

		const rows = await runnerDb.select().from(agentSessionRequests);
		const req = rows.find((r) => r.id === REQUEST_ID);
		if (!req) throw new Error("request not seeded");

		await composition.runSession(
			composition.runtimeDeps(runnerDb, eventBus, {
				runtime: buildProvisionDeps(runnerDb, eventBus),
				ports: { ...base.ports, sessionProvisioner: fakeProvisioner },
				composition: {
					...base.composition,
					writeback: { db: runnerDb, document: {} as never },
				},
			}),
			{ mode: "durable", request: req, completion: "admit" },
		);

		// By the time runSession resolves (via the admit-path barrier), the .catch
		// has fully executed and session_ended must have been emitted.
		const ended = capturedEnded.find((e) => e.requestId === REQUEST_ID);
		expect(ended, "session_ended must be emitted with requestId set").toBeDefined();
		expect(ended?.outcome).toBe("crashed");
		expect(ended?.agentId).toBe(AGENT_ID);
	});
});

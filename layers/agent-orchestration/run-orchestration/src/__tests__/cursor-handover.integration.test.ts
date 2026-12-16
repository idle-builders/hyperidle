/**
 * Agent resume via params.resume — the general path all harnesses use.
 *
 * When params.resume is set with a harnessSessionId and the adapter has
 * resumeSession, the provisioner calls resumeSession (not startSession).
 * When the adapter lacks resumeSession, the verdict message goes to startSession
 * as the opening instruction so the agent still receives it (AC#3).
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { agentRunConfig, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { afterEach, beforeEach, describe, vi } from "vitest";
import {
	buildRunningHarnessPorts,
	expect,
	type FakeHarnessAdapter,
	type ProvisionSessionDeps,
	type ProvisionSessionParams,
	test,
} from "../__testing__/test-fixtures.js";
import { createProvisioner } from "../provisioner.js";

function makeAdapterWithResume(): FakeHarnessAdapter & {
	resumeSession: ReturnType<typeof vi.fn>;
	startSession: ReturnType<typeof vi.fn>;
} {
	const startSession = vi.fn(async (config: { sessionId: string }) => ({
		sessionId: config.sessionId,
	}));
	const resumeSession = vi.fn(async (_nativeId: string, _msg: string, _cfg: unknown) => ({
		sessionId: "resumed-session",
	}));
	return {
		startSession,
		resumeSession,
		streamEvents: () => ({
			async *[Symbol.asyncIterator]() {
				/* empty — drain completes immediately */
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
	} as FakeHarnessAdapter & {
		resumeSession: ReturnType<typeof vi.fn>;
		startSession: ReturnType<typeof vi.fn>;
	};
}

function makeAdapterWithoutResume(): FakeHarnessAdapter & {
	startSession: ReturnType<typeof vi.fn>;
	resumeSession?: undefined;
} {
	const startSession = vi.fn(async (config: { sessionId: string }) => ({
		sessionId: config.sessionId,
	}));
	return {
		startSession,
		streamEvents: () => ({
			async *[Symbol.asyncIterator]() {
				/* empty — drain completes immediately */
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
	} as FakeHarnessAdapter & { startSession: ReturnType<typeof vi.fn>; resumeSession?: undefined };
}

async function seedAgent(
	db: HyperIdleDb,
	runnerDb: RunnerDb,
	agentId: string,
	harnessType = "cursor-agent",
): Promise<void> {
	await db.insert(users).values({
		id: agentId,
		kind: "ai",
		name: "Resume Test Agent",
		role: "builder",
		status: "active",
		createdAt: new Date().toISOString(),
	});
	await runnerDb.insert(agentRunConfig).values({
		agentUserId: agentId,
		harnessType,
	});
}

function makeDeps(
	runnerDb: RunnerDb,
	adapter: FakeHarnessAdapter,
	adapterType = "cursor-agent",
): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus: new EventBus(),
		adapterPool: {
			select: () => ({
				id: "test-pool-entry",
				adapter,
				meta: {
					name: adapterType,
					type: adapterType,
					modelProviders: [],
					maxConcurrent: 5,
				},
			}),
			release: () => undefined,
			describeSelectFailure: () => "no adapter",
			isAtCapacity: () => false,
		},
	};
}

describe("agent resume — general path", () => {
	const sandboxDirs: string[] = [];

	beforeEach(() => {
		const spacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "resume-spaces-"));
		sandboxDirs.push(spacesDir);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", spacesDir);
	});

	afterEach(() => {
		vi.unstubAllEnvs();
		for (const dir of sandboxDirs.splice(0)) {
			fs.rmSync(dir, { recursive: true, force: true });
		}
	});

	test("calls resumeSession when params.resume carries a harnessSessionId and adapter supports it", async ({
		db,
		runnerDb,
	}) => {
		const agentId = "resume-agent-1";
		await seedAgent(db, runnerDb, agentId);

		const prevSandbox = fs.mkdtempSync(path.join(os.tmpdir(), "resume-prev-"));
		sandboxDirs.push(prevSandbox);
		await runnerDb.insert(sessions).values({
			id: "resume-prev-session-1",
			agentId,
			modelTier: "fast",
			startedAt: new Date(Date.now() - 60_000).toISOString(),
			state: "done",
			sandboxSnapshot: prevSandbox,
			harnessSessionId: "native-session-abc",
			sourceKind: "assistant",
			sourceId: "msg-prev-1",
		});

		const adapter = makeAdapterWithResume();
		const deps = makeDeps(runnerDb, adapter);

		const params: ProvisionSessionParams = {
			taskId: null,
			agentId,
			productId: "task-free",
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
			resume: {
				sessionId: "resume-prev-session-1",
				harnessSessionId: "native-session-abc",
				sandboxPath: prevSandbox,
				threadId: "thread-1",
				agentId,
				decision: "answer",
				answer: { text: "Alice wrote in the conversation: hello" },
			},
		};

		const provisioner = createProvisioner(buildRunningHarnessPorts());
		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		expect(adapter.resumeSession).toHaveBeenCalledWith(
			"native-session-abc",
			expect.stringContaining("Alice wrote in the conversation: hello"),
			expect.objectContaining({ sandboxPath: prevSandbox }),
		);
		expect(adapter.startSession).not.toHaveBeenCalled();
	});

	test("calls startSession with verdict as instruction when adapter lacks resumeSession (AC#3)", async ({
		db,
		runnerDb,
	}) => {
		const agentId = "resume-agent-2";
		await seedAgent(db, runnerDb, agentId);

		const prevSandbox = fs.mkdtempSync(path.join(os.tmpdir(), "resume-prev2-"));
		sandboxDirs.push(prevSandbox);
		await runnerDb.insert(sessions).values({
			id: "resume-prev-session-2",
			agentId,
			modelTier: "fast",
			startedAt: new Date(Date.now() - 60_000).toISOString(),
			state: "done",
			sandboxSnapshot: prevSandbox,
			harnessSessionId: "native-session-def",
			sourceKind: "assistant",
			sourceId: "msg-prev-2",
		});

		const adapter = makeAdapterWithoutResume();
		const deps = makeDeps(runnerDb, adapter);

		const params: ProvisionSessionParams = {
			taskId: null,
			agentId,
			productId: "task-free",
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
			resume: {
				sessionId: "resume-prev-session-2",
				harnessSessionId: "native-session-def",
				sandboxPath: prevSandbox,
				threadId: "thread-2",
				agentId,
				decision: "answer",
				answer: { text: "Bob wrote in the conversation: proceed" },
			},
		};

		const provisioner = createProvisioner(buildRunningHarnessPorts());
		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		// Fresh session but verdict message delivered as instruction.
		expect(adapter.startSession).toHaveBeenCalledWith(
			expect.objectContaining({
				instruction: expect.stringContaining("Bob wrote in the conversation: proceed"),
			}),
		);
	});

	test("calls startSession normally when params.resume is absent", async ({ db, runnerDb }) => {
		const agentId = "resume-agent-3";
		await seedAgent(db, runnerDb, agentId);

		const adapter = makeAdapterWithResume();
		const deps = makeDeps(runnerDb, adapter);

		const params: ProvisionSessionParams = {
			taskId: null,
			agentId,
			productId: "task-free",
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
			callingThreadId: "thread-no-resume",
			transcript: [{ role: "user", content: "first message" }],
		};

		const provisioner = createProvisioner(buildRunningHarnessPorts());
		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);

		expect(adapter.startSession).toHaveBeenCalled();
		expect(adapter.resumeSession).not.toHaveBeenCalled();
	});
});

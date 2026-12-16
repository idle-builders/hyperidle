/**
 * Subscription wake prompt structure — proves the real assembler orients the
 * agent to `return_status`, speaks only if the subscription's instruction
 * asks it to, and names the harness's literal tool in the review paragraph.
 * All tests abort in onBeforeHarnessStart; no scripted adapter is needed.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { HyperIdleDb } from "@hyperidle/db";
import { users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import type { RunnerDb } from "@hyperidle/runner-db";
import { afterEach, describe, vi } from "vitest";
import type {
	ProvisionSessionDeps,
	ProvisionSessionParams,
	SessionLifecyclePorts,
} from "../__testing__/test-fixtures.js";
import {
	buildRunningHarnessPorts,
	expect,
	rejectingHarnessAdapter,
	test,
} from "../__testing__/test-fixtures.js";
import { createContextAssembler } from "../context.js";
import { createProvisioner } from "../provisioner.js";

function buildPorts(invokedTools: string[]): SessionLifecyclePorts {
	const realAssembler = createContextAssembler({
		filesystems: { startWatcher: () => ({ stop: () => {} }) },
	});
	return {
		...buildRunningHarnessPorts(),
		toolProvider: {
			buildToolRegistry: () => ({
				invoke: async (name: string) => {
					invokedTools.push(name);
					return { success: true, data: undefined };
				},
			}),
			toolsForRole: () => [],
			returnStatusToolForRegistry: () => ({ name: "return_status" }),
		},
		contextAssembly: {
			assembleAgentContext: async () => ({ itemCount: 0, durationMs: 0, manifestPath: "" }),
			beginAgentWriteback: () => ({ dispose: () => undefined }),
			assemblePrompt: async () => ({ assembledPrompt: "unused", personaToolsTokens: 0 }),
			assembleSubscriptionPrompt: async (input) => realAssembler.assembleSubscriptionPrompt(input),
			writeSandboxAgentsMd: () => undefined,
		},
	};
}

function buildDeps(runnerDb: RunnerDb, adapterType?: string): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus: new EventBus(),
		adapterPool: {
			select: () => ({
				id: "fake-adapter",
				adapter: rejectingHarnessAdapter(),
				meta: {
					name: "Fake",
					type: adapterType,
					modelProviders: [],
					maxConcurrent: 5,
				},
			}),
			release: () => undefined,
			describeSelectFailure: () => "test pool selected nothing",
			isAtCapacity: () => false,
		},
	};
}

function subscriptionParams(agentId: string, prompt: string | null): ProvisionSessionParams {
	return {
		taskId: null,
		agentId,
		productId: "no-team",
		agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
		contextBundle: {
			kind: "subscription",
			subscription: { id: "sub-stop-1", event: "task.changed", schedule: null },
			prompt,
			change: null,
			agent: { id: agentId, name: "Subscribed builder", role: "builder" },
			team: null,
			documents: [],
		},
		requestContext: {
			requestId: `req-${agentId}`,
			sourceKind: "subscription",
			sourceId: "sub-stop-1:change-1",
			sourceCorrelation: { subscriptionId: "sub-stop-1", changeId: "change-1" },
		},
	} as unknown as ProvisionSessionParams;
}

describe("a subscription wake's forced return is return_status, never send_message", () => {
	const sandboxDirs: string[] = [];
	afterEach(() => {
		vi.unstubAllEnvs();
		for (const dir of sandboxDirs.splice(0)) {
			fs.rmSync(dir, { recursive: true, force: true });
		}
	});

	async function seedAgent(db: HyperIdleDb, id: string): Promise<void> {
		await db.insert(users).values({
			id,
			kind: "ai",
			name: "Subscribed builder",
			role: "builder",
			status: "active",
			createdAt: new Date().toISOString(),
		});
	}

	/** Runs admit + run up to the harness start and returns the prompt the session would get. */
	async function composedPrompt(
		db: HyperIdleDb,
		runnerDb: RunnerDb,
		agentId: string,
		prompt: string | null,
		adapterType: string,
	): Promise<string> {
		await seedAgent(db, agentId);
		const sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "subscription-return-"));
		sandboxDirs.push(sandboxPath);
		vi.stubEnv("HYPERIDLE_SPACES_DIR", sandboxPath);
		const provisioner = createProvisioner(buildPorts([]));
		const captured: { assembledPrompt?: string } = {};
		const deps: ProvisionSessionDeps = {
			...buildDeps(runnerDb, adapterType),
			onBeforeHarnessStart: (ctx) => {
				captured.assembledPrompt = ctx.sessionConfig.assembledPrompt;
				return "abort";
			},
		};
		const params = subscriptionParams(agentId, prompt);
		const admitted = await provisioner.admit(deps, params);
		await provisioner.run(deps, params, admitted);
		return captured.assembledPrompt ?? "";
	}

	test("with no instruction written, the session is told so and left to decide — never told to stay silent", async ({
		db,
		runnerDb,
	}) => {
		const prompt = await composedPrompt(db, runnerDb, "agent-sub-empty", null, "claude-code");

		expect(prompt).toContain("### What happened");
		expect(prompt).not.toContain("### Instruction");
		expect(prompt).toContain(
			"Nobody has written an instruction for this event yet — decide for yourself whether it needs anything from you.",
		);
		expect(prompt).toContain("call `mcp__hyperidle__return_status`");
		expect(prompt).not.toContain("Speak only if");
	});

	test("with an instruction written, the session speaks only if it asks", async ({
		db,
		runnerDb,
	}) => {
		const prompt = await composedPrompt(
			db,
			runnerDb,
			"agent-sub-written",
			"Tell me when a task is done.",
			"claude-code",
		);

		expect(prompt).toContain("### Instruction");
		expect(prompt).toContain("Speak only if the subscription's instruction above asks you to.");
		expect(prompt).not.toContain("Nobody has written an instruction");
	});

	test("the review paragraph names the harness's literal send_message tool and the review's fields", async ({
		db,
		runnerDb,
	}) => {
		const claude = await composedPrompt(db, runnerDb, "agent-sub-review-1", null, "claude-code");
		const opencode = await composedPrompt(db, runnerDb, "agent-sub-review-2", null, "opencode");

		expect(claude).toContain("## When work needs a person");
		expect(claude).toContain("`mcp__hyperidle__send_message`");
		expect(claude).not.toContain("`send_message`");
		expect(claude).not.toContain('type "review"');
		for (const field of ["`review`", "`title`", "`reasoning`", "`parts`", "`flags`", "`anchor`"]) {
			expect(claude).toContain(field);
		}
		expect(opencode).toContain("`hyperidle_send_message`");
	});
});

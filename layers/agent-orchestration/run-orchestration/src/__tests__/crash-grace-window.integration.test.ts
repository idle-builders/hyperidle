/**
 * Grace-window hang fix: when the harness crashes (emits an error event) but
 * its stream never ends, the provisioner must kill the process after a short
 * grace window and return a crashed result — not block indefinitely.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import type { HarnessEvent } from "@hyperidle/harness-protocol";
import type { RunnerDb } from "@hyperidle/runner-db";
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

/** Adapter: yields one error event then blocks until `stopSession` is called. */
function buildHangingErrorAdapter(): FakeHarnessAdapter {
	let resolveHang: (() => void) | null = null;
	return {
		startSession: async (config) => ({ sessionId: config.sessionId }),
		streamEvents: () => ({
			async *[Symbol.asyncIterator](): AsyncGenerator<HarnessEvent, void, undefined> {
				yield {
					type: "error" as const,
					code: "PROCESS_EXIT",
					message: "process died: exit code 1",
				};
				await new Promise<void>((resolve) => {
					resolveHang = resolve;
				});
			},
		}),
		stopSession: async () => {
			resolveHang?.();
			resolveHang = null;
			return { outcome: "completed" as const, tokenUsage: { byTier: {} } };
		},
		getCapabilities: () => ({
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: false,
			returnEnforcement: "none" as const,
		}),
	};
}

function buildDeps(runnerDb: RunnerDb): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus: new EventBus(),
		adapterPool: {
			select: () => ({
				id: "hang-adapter",
				adapter: buildHangingErrorAdapter(),
				meta: { name: "HangTest", type: undefined, modelProviders: [], maxConcurrent: 5 },
			}),
			release: () => undefined,
			describeSelectFailure: () => "hang adapter always selects",
			isAtCapacity: () => false,
		},
	};
}

describe("provisioner.run — grace window for hanging crash", () => {
	let spacesDir: string;

	beforeEach(() => {
		spacesDir = fs.mkdtempSync(path.join(os.tmpdir(), "grace-window-spaces-"));
		vi.stubEnv("HYPERIDLE_SPACES_DIR", spacesDir);
	});

	afterEach(() => {
		vi.unstubAllEnvs();
		fs.rmSync(spacesDir, { recursive: true, force: true });
	});

	test("run exits as crashed within the grace window when the stream never ends", async ({
		db,
		runnerDb,
	}) => {
		await db.insert(users).values({
			id: "agent-grace",
			kind: "ai",
			name: "GraceAgent",
			role: "builder",
			status: "active",
			createdAt: new Date().toISOString(),
		});

		const provisioner = createProvisioner(buildRunningHarnessPorts());
		const params = {
			taskId: null,
			agentId: "agent-grace",
			productId: "task-free",
			callingThreadId: "thread-grace-1",
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
		} as ProvisionSessionParams;

		const deps = buildDeps(runnerDb);
		const admitted = await provisioner.admit(deps, params);

		// Fake only setTimeout/clearTimeout so the grace-window timer is under our
		// control; Promises and DB ops stay real.
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
		try {
			const runPromise = provisioner.run(deps, params, admitted);
			// Advance past the 2 s grace window so the provisioner stops the process.
			await vi.advanceTimersByTimeAsync(2_100);
			const result = await runPromise;

			expect(result.outcome).toBe("crashed");
			// errorMessage is spread into the result but absent from the TS interface.
			expect((result as { errorMessage?: string }).errorMessage).toContain(
				"process died: exit code 1",
			);
		} finally {
			vi.useRealTimers();
		}
	});
});

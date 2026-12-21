import { EventBus } from "@hyperidle/event-bus";
import type { AgentSessionRequest, RunnerDb } from "@hyperidle/runner-db";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as runConfigStore from "../agent-run-config-store.js";
import type { RuntimeDeps, RuntimePorts } from "../contracts.js";
import { ConcurrencyLimitError } from "../errors.js";
import { ScopePauses } from "../scope-pauses.js";

const state = vi.hoisted(() => ({
	failWritebackStart: false,
	writebackDispose: vi.fn(),
	runSessionThrows: null as ((requestId: string) => Error | undefined) | null,
}));

vi.mock("../context.js", () => ({ createContextAssembler: vi.fn(() => ({})) }));
vi.mock("../runtime.js", async (importOriginal) => ({
	...(await importOriginal<typeof import("../runtime.js")>()),
	runSession: vi.fn(async (_deps, { request }: { request: AgentSessionRequest }) => {
		const error = state.runSessionThrows?.(request.id);
		if (error) throw error;
	}),
}));
vi.mock("../provisioner.js", () => ({
	createProvisioner: vi.fn(() => ({ admit: vi.fn(), run: vi.fn() })),
}));
vi.mock("../writeback-processor.js", () => ({
	createWritebackProcessor: vi.fn(() => ({
		subscribe: vi.fn(() => {
			if (state.failWritebackStart) throw new Error("writeback failed");
			return state.writebackDispose;
		}),
	})),
}));

import { runSession } from "../runtime.js";
import { startRuntime } from "../start-runtime.js";

function deferred(): { readonly promise: Promise<void>; readonly resolve: () => void } {
	let resolve: () => void = () => {};
	const promise = new Promise<void>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}

function deps(): RuntimeDeps {
	const ports = {
		sessionRequests: {
			listSessionRequests: vi.fn(async () => []),
			claimSessionRequest: vi.fn(async () => null),
		},
		sessionLifecycle: {
			recoverRequestedTerminations: vi.fn(async () => 0),
		},
	} as unknown as RuntimePorts;
	return {
		db: {
			update: () => ({ set: () => ({ where: async () => undefined }) }),
		} as unknown as RunnerDb,
		eventBus: new EventBus(),
		ports,
		composition: {
			context: {} as RuntimeDeps["composition"]["context"],
			provisioner: {} as NonNullable<RuntimeDeps["composition"]["provisioner"]>,
			writeback: {} as NonNullable<RuntimeDeps["composition"]["writeback"]>,
		},
	};
}

describe("startRuntime resource ownership", () => {
	afterEach(() => {
		state.failWritebackStart = false;
		state.runSessionThrows = null;
		vi.clearAllMocks();
		vi.useRealTimers();
	});

	it("reports that the runner stopped unexpectedly when recovering an interrupted run", async () => {
		const runtimeDeps = deps();
		if (!runtimeDeps.ports) throw new Error("test runtime ports missing");
		runtimeDeps.ports.sessionRequests.listSessionRequests = vi
			.fn(async (): Promise<AgentSessionRequest[]> => [])
			.mockResolvedValueOnce([
				{ id: "request-1", serverSessionId: "server-session-1" } as AgentSessionRequest,
			]);
		runtimeDeps.ports.sessionLifecycle.transitionAgentRunLifecycle = vi.fn();
		const report = vi.fn();
		const runtime = await startRuntime({
			...runtimeDeps,
			ports: { ...runtimeDeps.ports, sessionReporter: { report } },
		});
		await runtime.dispose();

		expect(report).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				sessionId: "server-session-1",
				outcome: "failed",
				failureReason: "The runner stopped unexpectedly.",
			}),
		);
	});

	it("disposes every resource exactly once", async () => {
		vi.useFakeTimers();
		const runtime = await startRuntime(deps());
		await runtime.dispose();
		await runtime.dispose();

		expect(state.writebackDispose).toHaveBeenCalledOnce();
	});

	it("stops new claim drains and waits for an active drain before disposal completes", async () => {
		vi.useFakeTimers();
		const runtimeDeps: RuntimeDeps = {
			...deps(),
			runtime: {} as NonNullable<RuntimeDeps["runtime"]>,
		};
		const entered = deferred();
		const release = deferred();
		const disposalReachedShutdown = deferred();
		let claimCalls = 0;
		let listCalls = 0;
		if (!runtimeDeps.ports) throw new Error("test runtime ports missing");
		runtimeDeps.ports.sessionRequests.listSessionRequests = vi.fn(async () => {
			listCalls += 1;
			if (listCalls > 1) disposalReachedShutdown.resolve();
			return [];
		});
		runtimeDeps.ports.sessionRequests.claimSessionRequest = vi.fn(async () => {
			claimCalls += 1;
			if (claimCalls > 1) {
				entered.resolve();
				await release.promise;
			}
			return null;
		});
		const runtime = await startRuntime(runtimeDeps);
		vi.advanceTimersByTime(1_000);
		await entered.promise;

		const disposal = runtime.dispose();
		let disposed = false;
		void disposal.then(() => {
			disposed = true;
		});
		await disposalReachedShutdown.promise;
		await Promise.resolve();
		await Promise.resolve();
		expect(disposed).toBe(false);

		release.resolve();
		await disposal;
		await vi.advanceTimersByTimeAsync(2_000);
		expect(claimCalls).toBe(2);
	});

	it("stops every live agent on disposal instead of waiting for it to finish", async () => {
		vi.useFakeTimers();
		const runtimeDeps = deps();
		if (!runtimeDeps.ports) throw new Error("test runtime ports missing");
		const runtime = await startRuntime(runtimeDeps);
		runtimeDeps.ports.sessionRequests.listSessionRequests = vi.fn(async () => [
			{ id: "request-1", sessionId: "session-1" } as AgentSessionRequest,
		]);
		const abortSessionRun = vi.fn(async () => true);
		runtimeDeps.ports.sessionRequests.abortSessionRun = abortSessionRun;
		runtimeDeps.ports.sessionLifecycle.requestAgentTermination = vi.fn(
			async () => "accepted" as const,
		);

		await runtime.dispose();

		expect(abortSessionRun).toHaveBeenCalledWith("session-1", "stop");
	});

	it("stops the claim loop when a later startup stage fails", async () => {
		vi.useFakeTimers();
		state.failWritebackStart = true;
		const runtimeDeps: RuntimeDeps = {
			...deps(),
			runtime: {} as NonNullable<RuntimeDeps["runtime"]>,
		};
		let claimCalls = 0;
		if (!runtimeDeps.ports) throw new Error("test runtime ports missing");
		runtimeDeps.ports.sessionRequests.claimSessionRequest = vi.fn(async () => {
			claimCalls += 1;
			return null;
		});
		await expect(startRuntime(runtimeDeps)).rejects.toThrow("writeback failed");
		const callsAtFailure = claimCalls;
		await vi.advanceTimersByTimeAsync(5_000);
		expect(claimCalls).toBe(callsAtFailure);
	});

	it("continues disposal after a disposer throws and retains the first error", async () => {
		vi.useFakeTimers();
		const runtime = await startRuntime(deps());
		state.writebackDispose.mockImplementationOnce(() => {
			throw new Error("writeback dispose failed");
		});

		await expect(runtime.dispose()).rejects.toThrow("writeback dispose failed");
		expect(state.writebackDispose).toHaveBeenCalledOnce();
	});

	/**
	 * @lore: `MAX_SAFE_CLAIMS` bounds the claim mock so a `for (;;)` reclaim loop on a never-freeing slot fails fast instead of hanging.
	 */
	it("runs another folder for the same agent while a busy request waits for the next wake", async () => {
		vi.useFakeTimers();
		const MAX_SAFE_CLAIMS = 25;
		const runtimeDeps: RuntimeDeps = {
			...deps(),
			runtime: {} as NonNullable<RuntimeDeps["runtime"]>,
		};
		const stuckRequest = {
			id: "request-concurrency-stuck",
			agentId: "agent-concurrency-test",
		} as unknown as AgentSessionRequest;
		const readyRequest = { ...stuckRequest, id: "request-ready" };
		state.runSessionThrows = (id) =>
			id === stuckRequest.id
				? new ConcurrencyLimitError("agent-concurrency-test", "/spaces/agent/tasks/t1")
				: undefined;
		let readyClaimed = false;
		let claimCalls = 0;
		if (!runtimeDeps.ports) throw new Error("test runtime ports missing");
		runtimeDeps.ports.sessionRequests.claimSessionRequest = vi.fn(async (_db, selector) => {
			claimCalls += 1;
			if (claimCalls > MAX_SAFE_CLAIMS) {
				throw new Error(
					`drainAgentSessionRequests reclaimed a ConcurrencyLimitError-released request ${claimCalls} times in one drain call — busy-loop regression`,
				);
			}
			if (!("next" in selector) || selector.skipAgentIds?.includes(stuckRequest.agentId))
				return null;
			if (!selector.skipRequestIds?.includes(stuckRequest.id)) return stuckRequest;
			if (readyClaimed) return null;
			readyClaimed = true;
			return readyRequest;
		});
		runtimeDeps.ports.sessionRequests.findSessionRequest = vi.fn(
			async () => undefined,
		) as unknown as RuntimePorts["sessionRequests"]["findSessionRequest"];

		const runtime = await startRuntime(runtimeDeps);
		try {
			expect(runSession).toHaveBeenNthCalledWith(
				2,
				expect.anything(),
				expect.objectContaining({ request: readyRequest }),
			);
			expect(claimCalls).toBe(3);
			await vi.advanceTimersByTimeAsync(1_000);
			expect(claimCalls).toBe(5);
		} finally {
			await runtime.dispose();
		}
	});
});

describe("startRuntime retry effects", () => {
	afterEach(() => {
		vi.restoreAllMocks();
		vi.clearAllMocks();
		vi.useRealTimers();
	});

	it.each([
		[
			"crashed",
			"not logged in",
			undefined,
			["lookup", "pause:account:configured", "release", "requeue", "account"],
		],
		["crashed", "rate limit", "actual", ["pause:account:actual", "release", "requeue"]],
		["crashed", "failed to connect", undefined, ["pause:network:runner", "release", "requeue"]],
		[
			"crashed",
			"model is not supported when using codex",
			undefined,
			["pause:agent:worker", "release", "requeue", "note"],
		],
		["crashed", "prompt is too long", undefined, ["release", "report", "note"]],
		["crashed", undefined, undefined, ["release", "requeue:stale crash"]],
		["not_returned", "not logged in", undefined, ["release", "requeue"]],
	] as const)(
		"applies the ordered effects for %s (%s)",
		async (outcome, errorMessage, harnessType, expected) => {
			vi.useFakeTimers();
			const effects: string[] = [];
			const runtimeDeps = deps();
			const { eventBus, ports } = runtimeDeps;
			if (!(eventBus && ports)) throw new Error("test runtime wiring missing");
			vi.spyOn(runConfigStore, "readAgentRunConfig").mockImplementation(async () => {
				effects.push("lookup");
				return { ...runConfigStore.DEFAULT_AGENT_RUN_CONFIG, harnessType: "configured" };
			});
			const pause = ScopePauses.prototype.pause;
			vi.spyOn(ScopePauses.prototype, "pause").mockImplementation(function (
				this: ScopePauses,
				...args
			) {
				effects.push(`pause:${args[0]}`);
				pause.apply(this, args);
			});
			vi.spyOn(ScopePauses.prototype, "releaseProbe").mockImplementation(() => {
				effects.push("release");
			});
			const request = {
				streamId: "thread:conversation",
				payloadJson: "{}",
				serverSessionId: "server-session",
				attemptCount: 0,
				errorMessage: "stale crash",
			} as AgentSessionRequest;
			ports.sessionRequests.findSessionRequest = vi.fn(
				async () => request,
			) as unknown as RuntimePorts["sessionRequests"]["findSessionRequest"];
			ports.sessionRequests.requeueRun = vi.fn(async (_db, _request, opts) => {
				effects.push(opts && "previousError" in opts ? `requeue:${opts.previousError}` : "requeue");
				return request;
			});
			const report = vi.fn(async () => {
				effects.push("report");
			});
			const accountTrouble = vi.fn(() => {
				effects.push("account");
			});
			eventBus.on("run_failed_permanently", (event) => {
				effects.push(`note:${event.streamId}:${event.threadId}:${event.failureReason}`);
			});
			const runtime = await startRuntime({
				...runtimeDeps,
				ports: { ...ports, sessionReporter: { report }, agentNotify: { accountTrouble } },
			});
			try {
				eventBus.emit({
					type: "session_ended",
					outcome,
					streamId: "session",
					sessionId: "session",
					requestId: "request",
					agentId: "worker",
					sourceKind: "assistant",
					sourceId: "assistant",
					taskId: null,
					errorMessage,
					harnessType,
					timestamp: Date.now(),
				});
				await vi.advanceTimersByTimeAsync(0);
				expect(effects).toEqual(
					expected.map((effect) =>
						effect === "note" ? `note:thread:conversation:conversation:${errorMessage}` : effect,
					),
				);
			} finally {
				await runtime.dispose();
			}
		},
	);
});

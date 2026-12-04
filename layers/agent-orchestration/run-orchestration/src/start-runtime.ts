import { EventBus } from "@hyperidle/event-bus";
import { type RunnerDb, sessions } from "@hyperidle/runner-db";
import { and, eq } from "drizzle-orm";
import { classifyRunFailure } from "./classify-failure.js";
import { createContextAssembler } from "./context.js";
import type { RuntimeDeps, RuntimeHandle, RuntimePorts } from "./contracts.js";
import { createProvisioner } from "./provisioner.js";
import { runSession } from "./runtime.js";
import { createWritebackProcessor } from "./writeback-processor.js";

async function recoverRunningRequests(
	db: RunnerDb,
	eventBus: EventBus,
	ports: RuntimePorts,
): Promise<void> {
	const running = await ports.sessionRequests.listSessionRequests(db, { status: "running" });
	for (const request of running) {
		const [session] = request.sessionId
			? await db
					.select()
					.from(sessions)
					.where(and(eq(sessions.id, request.sessionId), eq(sessions.requestId, request.id)))
					.limit(1)
			: [];
		if (session?.state === "done" || session?.state === "crashed") {
			await ports.sessionLifecycle.transitionAgentRunLifecycle(db, eventBus, {
				requestId: request.id,
				state: session.state === "done" ? "completed" : "failed",
				sessionId: session.id,
				...(session.state === "crashed" ? { failureCode: "RUNTIME_LOST" } : {}),
			});
			continue;
		}
		if (session) {
			await db
				.update(sessions)
				.set({ state: "crashed", outcome: "crashed", endedAt: new Date().toISOString() })
				.where(and(eq(sessions.id, session.id), eq(sessions.state, "active")));
		}
		await ports.sessionLifecycle.transitionAgentRunLifecycle(db, eventBus, {
			requestId: request.id,
			state: "failed",
			...(request.sessionId
				? { sessionId: request.sessionId }
				: { claimToken: request.claimToken ?? undefined }),
			failureCode: "RUNTIME_LOST",
		});
	}
}

function resolveEventBus(deps: RuntimeDeps): EventBus {
	return deps.eventBus ?? new EventBus();
}

function assertStartable(deps: RuntimeDeps): asserts deps is RuntimeDeps & {
	ports: RuntimePorts;
	composition: RuntimeDeps["composition"] & {
		provisioner: NonNullable<RuntimeDeps["composition"]["provisioner"]>;
		writeback: NonNullable<RuntimeDeps["composition"]["writeback"]>;
	};
} {
	if (!(deps.ports && deps.composition.provisioner && deps.composition.writeback)) {
		throw new Error("startRuntime requires ports, provisioner, and writeback composition");
	}
}

/** Only this drain executes request rows. */
async function drainAgentSessionRequests(deps: RuntimeDeps): Promise<number> {
	assertStartable(deps);
	if (!deps.runtime) return 0;
	let consumed = 0;
	const atLimit = new Set<string>();
	for (;;) {
		const request = await deps.ports.sessionRequests.claimSessionRequest(
			deps.db,
			{ next: true, skipAgentIds: [...atLimit] },
			{ workerId: "agent-layer", now: new Date(), leaseMs: 30_000 },
		);
		if (!request) return consumed;
		try {
			await runSession(deps, {
				mode: "durable",
				request,
				modelTier: "workhorse",
				completion: "admit",
			});
			consumed += 1;
		} catch (error) {
			const failure = classifyAdmissionFailure(error);
			// @lore: catch block — runClaimedRequest terminalizes before rethrowing; ConcurrencyLimitError → pending, others → failed; retrying would double-terminalize
			// @lore: ConcurrencyLimitError — skip that agent for this pass so it never blocks others; reclaiming it here busy-spins at 100% CPU; next wake() retries
			if (failure.code === "CONCURRENCY_LIMIT") atLimit.add(request.agentId);
		}
	}
}

type AgentAdmissionFailureCode =
	| "CONCURRENCY_LIMIT"
	| "MISSING_CREDENTIAL"
	| "NO_ELIGIBLE_HARNESS"
	| "INTERNAL_ERROR";

/** Stable public projection; private runtime messages never cross the API boundary. */
function classifyAdmissionFailure(error: unknown): {
	readonly code: AgentAdmissionFailureCode;
	readonly status: 422 | 429 | 500;
} {
	const name = error instanceof Error ? error.name : "Error";
	switch (name) {
		case "ConcurrencyLimitError":
			return { code: "CONCURRENCY_LIMIT", status: 429 };
		case "MissingCredentialError":
			return { code: "MISSING_CREDENTIAL", status: 500 };
		case "NoEligibleHarnessError":
			return { code: "NO_ELIGIBLE_HARNESS", status: 422 };
		default:
			return { code: "INTERNAL_ERROR", status: 500 };
	}
}

async function markRunningAgentSessionRequestsForShutdown(
	db: RunnerDb,
	ports: RuntimePorts,
): Promise<number> {
	const running = await ports.sessionRequests.listSessionRequests(db, { status: "running" });
	let marked = 0;
	for (const request of running) {
		const result = await ports.sessionLifecycle.requestAgentTermination(db, {
			requestId: request.id,
			reason: "shutdown",
		});
		if (result === "accepted") marked += 1;
		// The mark alone leaves a live agent process running after the server is gone.
		if (request.sessionId) await ports.sessionRequests.abortSessionRun(request.sessionId, "stop");
	}
	return marked;
}

function disposeAll(disposers: Array<() => void>): unknown {
	let firstError: unknown;
	for (const dispose of disposers.reverse()) {
		try {
			dispose();
		} catch (error) {
			firstError ??= error;
		}
	}
	return firstError;
}

/**
 * Opaque composition-root seam. Domain code gets no create/execute callback.
 *
 * @lore: boot wiring — awaited first sweep before readiness: recover running-request custody, stored termination causes, reap terminal rows; drain starts after
 */
interface AgentLayerHandle {
	readonly stop: () => void;
	readonly join: () => Promise<void>;
}

/** Backoff ladder in milliseconds for retryable failures (indexed by attempt number, capped). */
const RETRY_BACKOFF_MS = [30_000, 120_000, 600_000] as const;
/** Maximum total attempts before a run is declared permanently failed. */
const MAX_ATTEMPTS = 3;
/** Account-trouble backoff ladder (longer, capped at 5 min). */
const ACCOUNT_TROUBLE_BACKOFF_MS = [30_000, 120_000, 300_000] as const;

function humanReadableReason(errorCode: string | null, errorMessage: string | null): string {
	const msg = errorMessage ?? errorCode ?? "unknown reason";
	if (msg.length > 120) return `${msg.slice(0, 120)}…`;
	return msg;
}

async function bootAgentLayer(deps: RuntimeDeps): Promise<AgentLayerHandle> {
	assertStartable(deps);
	const runtime = deps.runtime;
	const eventBus = resolveEventBus(deps);
	await recoverRunningRequests(deps.db, eventBus, deps.ports);
	await deps.ports.sessionLifecycle.recoverRequestedTerminations(deps.db, eventBus);

	// Track agents currently in account-trouble state to deduplicate desktop notices.
	const accountTroubleAgents = new Set<string>();

	// Retry orchestration: subscribe to session_ended and re-queue or permanently fail.
	const unsubRetry = eventBus.on("session_ended", (event) => {
		if (event.outcome !== "crashed" && event.outcome !== "not_returned") {
			// Successful or stopped: clear any account-trouble flag for this agent.
			accountTroubleAgents.delete(event.agentId);
			return;
		}
		if (!event.requestId) return;
		const { requestId, agentId, streamId, sourceKind, sourceId, taskId } = event;
		if (!(sourceKind && sourceId)) return;

		void (async () => {
			const request = await deps.ports.sessionRequests.findSessionRequest(deps.db, {
				by: "id",
				requestId,
			});
			if (!request) return;

			const kind = classifyRunFailure({
				outcome: event.outcome as "crashed" | "not_returned",
				errorName: request.errorCode ?? undefined,
				errorMessage: request.errorMessage ?? undefined,
			});

			// (c) Permanent failure — no retry.
			if (kind === "wont_fix_itself") {
				eventBus.emit({
					type: "run_failed_permanently",
					streamId,
					agentId,
					sourceKind,
					sourceId,
					taskId: taskId ?? null,
					failureReason: humanReadableReason(request.errorCode, request.errorMessage),
					timestamp: Date.now(),
				});
				return;
			}

			// (d) Not returned — retry once, then give up.
			if (kind === "not_returned") {
				if (request.attemptCount >= 1) {
					eventBus.emit({
						type: "run_failed_permanently",
						streamId,
						agentId,
						sourceKind,
						sourceId,
						taskId: taskId ?? null,
						failureReason: "It ran but did not finish. I stopped retrying.",
						timestamp: Date.now(),
					});
					return;
				}
				await deps.ports.sessionRequests.requeueRun(deps.db, request, { backoffMs: 30_000 });
				return;
			}

			// (a) Account trouble — pause with growing backoff; send one desktop notice.
			if (kind === "account_trouble") {
				if (request.attemptCount >= MAX_ATTEMPTS - 1) {
					eventBus.emit({
						type: "run_failed_permanently",
						streamId,
						agentId,
						sourceKind,
						sourceId,
						taskId: taskId ?? null,
						failureReason: humanReadableReason(request.errorCode, request.errorMessage),
						timestamp: Date.now(),
					});
					accountTroubleAgents.delete(agentId);
					return;
				}
				const backoffMs = ACCOUNT_TROUBLE_BACKOFF_MS[request.attemptCount] ?? 300_000;
				await deps.ports.sessionRequests.requeueRun(deps.db, request, { backoffMs });
				if (!accountTroubleAgents.has(agentId)) {
					accountTroubleAgents.add(agentId);
					deps.ports.agentNotify?.accountTrouble(
						agentId,
						humanReadableReason(request.errorCode, request.errorMessage),
					);
				}
				return;
			}

			// (b) Likely temporary — retry up to MAX_ATTEMPTS total.
			if (request.attemptCount >= MAX_ATTEMPTS - 1) {
				eventBus.emit({
					type: "run_failed_permanently",
					streamId,
					agentId,
					sourceKind,
					sourceId,
					taskId: taskId ?? null,
					failureReason: humanReadableReason(request.errorCode, request.errorMessage),
					timestamp: Date.now(),
				});
				return;
			}
			const backoffMs = RETRY_BACKOFF_MS[request.attemptCount] ?? 600_000;
			await deps.ports.sessionRequests.requeueRun(deps.db, request, { backoffMs });
		})();
	});

	// @lore: dispose — service lane reuses fixture DB after dispose(); stop triggers synchronously first, then join the async wake path before DB is truncated
	let stopping = false;
	let active: Promise<void> | null = null;
	const failures: unknown[] = [];
	let joinPromise: Promise<void> | null = null;
	const wake = (): Promise<void> => {
		if (stopping) return Promise.resolve();
		if (active) return active;
		const observed = (async () => {
			if (runtime) await drainAgentSessionRequests(deps);
		})();
		active = observed;
		void observed.then(
			() => {
				if (active === observed) active = null;
			},
			(error: unknown) => {
				failures.push(error);
				if (active === observed) active = null;
			},
		);
		return observed;
	};
	await wake();
	// The 1-second poll is the drain trigger and covers process-death recovery.
	const timer = setInterval(() => void wake(), 1_000);
	timer.unref();
	const stop = (): void => {
		if (stopping) return;
		stopping = true;
		clearInterval(timer);
		unsubRetry();
	};
	const join = (): Promise<void> => {
		stop();
		if (!joinPromise) {
			joinPromise = (async () => {
				if (active) await active.catch(() => undefined);
				const retained = failures.splice(0);
				if (retained.length === 1) throw retained[0];
				if (retained.length > 1) {
					throw new AggregateError(retained, "Agent runtime drains failed");
				}
			})();
		}
		return joinPromise;
	};
	return { stop, join };
}

/** Start recovery, durable drains, and reapers as one owned runtime resource. */
export async function startRuntime(deps: RuntimeDeps): Promise<RuntimeHandle> {
	assertStartable(deps);
	const eventBus = resolveEventBus(deps);
	const contextAssembly = createContextAssembler(deps.composition.context);
	const provisionerPorts = { ...deps.composition.provisioner, contextAssembly };
	const provisioner = createProvisioner(provisionerPorts);
	type AdmitInput = Parameters<typeof provisioner.admit>[1];
	type RunInput = Parameters<typeof provisioner.run>[1];
	type Admitted = Parameters<typeof provisioner.run>[2];
	const ports: RuntimePorts = {
		...deps.ports,
		sessionProvisioner: deps.ports.sessionProvisioner ?? {
			admitSession: (runtimeDeps, bundle) =>
				provisioner.admit(
					runtimeDeps as Parameters<typeof provisioner.admit>[0],
					bundle as AdmitInput,
				),
			runSession: (runtimeDeps, bundle, admitted, onStarted) =>
				provisioner.run(
					runtimeDeps as Parameters<typeof provisioner.run>[0],
					bundle as RunInput,
					admitted as Admitted,
					onStarted,
				),
		},
	};
	const ownedDeps = { ...deps, eventBus, ports };
	const disposers: Array<() => void> = [];
	let joinAgentLayer: (() => Promise<void>) | undefined;
	try {
		const agentLayer = await bootAgentLayer(ownedDeps);
		disposers.push(agentLayer.stop);
		joinAgentLayer = agentLayer.join;
		disposers.push(
			createWritebackProcessor().subscribe({ ...deps.composition.writeback, eventBus }),
		);
	} catch (error) {
		disposeAll(disposers);
		await joinAgentLayer?.().catch(() => undefined);
		throw error;
	}
	let disposed = false;
	return {
		async dispose() {
			if (disposed) return;
			disposed = true;
			const firstError = disposeAll(disposers);
			let shutdownError: unknown;
			let drainError: unknown;
			try {
				await markRunningAgentSessionRequestsForShutdown(deps.db, ports);
			} catch (error) {
				shutdownError = error;
			}
			try {
				await joinAgentLayer?.();
			} catch (error) {
				drainError = error;
			}
			if (firstError) throw firstError;
			if (shutdownError) throw shutdownError;
			if (drainError) throw drainError;
		},
	};
}

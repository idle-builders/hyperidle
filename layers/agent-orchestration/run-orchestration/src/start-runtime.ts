import { createLogger } from "@hyperidle/diagnostics";
import { EventBus } from "@hyperidle/event-bus";
import { type AgentSessionRequest, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { and, eq } from "drizzle-orm";
import { readAgentRunConfig } from "./agent-run-config-store.js";
import { classifyRunFailure, isRunNoRetry } from "./classify-failure.js";
import { createContextAssembler } from "./context.js";
import type { RuntimeDeps, RuntimeHandle, RuntimePorts } from "./contracts.js";
import { ConcurrencyLimitError } from "./errors.js";
import { createProvisioner } from "./provisioner.js";
import { extractCallingThreadId, runSession, sessionFailureReason } from "./runtime.js";
import { ScopePauses } from "./scope-pauses.js";
import { createWritebackProcessor } from "./writeback-processor.js";

const logger = createLogger({ pkg: "run-orchestration.start-runtime" });

/** Report give-up to the original server session so the team sees one session per run end as failed. */
async function reportGiveUp(
	ports: RuntimePorts,
	request: AgentSessionRequest,
	failureReason: string,
): Promise<void> {
	const sessionId = request.serverSessionId ?? request.sessionId;
	if (!sessionId) return;
	await ports.sessionReporter?.report({
		agentId: request.agentId,
		sessionId,
		taskId: request.taskId ?? null,
		threadId: extractCallingThreadId(request.payloadJson),
		state: "ended",
		outcome: "failed",
		failureReason,
	});
}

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
		const recoverySessionId = request.serverSessionId ?? request.sessionId;
		if (recoverySessionId) {
			await ports.sessionReporter?.report({
				agentId: request.agentId,
				sessionId: recoverySessionId,
				taskId: request.taskId ?? null,
				threadId: extractCallingThreadId(request.payloadJson),
				state: "ended",
				outcome: "failed",
				failureReason: "It stopped when the app closed.",
			});
		}
	}

	// A crash during admission can leave a folder reserved before its request is running.
	await db
		.update(sessions)
		.set({ state: "crashed", outcome: "crashed", endedAt: new Date().toISOString() })
		.where(eq(sessions.state, "active"));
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
		case "PoolAtCapacityError":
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

/** Backoff ladders (ms, indexed by attempt count; last entry caps). */
const ACCOUNT_BACKOFF_MS = [30_000, 120_000, 300_000] as const;
const NETWORK_BACKOFF_MS = [30_000, 60_000, 120_000, 300_000] as const;
const RUN_BACKOFF_MS = [30_000, 120_000, 600_000] as const;
const NOT_RETURNED_BACKOFF_MS = 30_000;
// @lore: AGENT_BACKOFF_MS — 1-hour retry for harness-not-installed / agent-deactivated; long enough that a human can fix the setup
const AGENT_BACKOFF_MS = 60 * 60_000;
// @lore: RUN_GIVE_UP_AFTER — 3 total attempts (attempt 0, 1, 2); give up when attemptCount reaches this
const RUN_GIVE_UP_AFTER = 2;
// @lore: NETWORK_NOTICE_AFTER_MS — network notice sent only after 2 min of continuous pause to avoid false alarms for brief blips
const NETWORK_NOTICE_AFTER_MS = 2 * 60_000;

async function bootAgentLayer(deps: RuntimeDeps): Promise<AgentLayerHandle> {
	assertStartable(deps);
	const runtime = deps.runtime;
	const db = deps.db;
	const ports = deps.ports;
	const eventBus = resolveEventBus(deps);
	await recoverRunningRequests(db, eventBus, ports);
	await ports.sessionLifecycle.recoverRequestedTerminations(db, eventBus);

	// Pause state keyed by scope: "account:<harnessType>", "network:runner",
	// "network:provider:<harnessType>", "agent:<agentId>".
	// @lore: probe window — entry stays alive until a probe succeeds; deleting on timeout would reset noticeSent and fire a new notice every backoff cycle
	const pausedScopes = new ScopePauses();

	/** Only this drain executes request rows. */
	async function drainAgentSessionRequests(): Promise<number> {
		if (!runtime) return 0;
		let consumed = 0;
		const skipAgentIds = new Set<string>();
		const skipRequestIds = new Set<string>();
		for (;;) {
			const request = await ports.sessionRequests.claimSessionRequest(
				db,
				{ next: true, skipAgentIds: [...skipAgentIds], skipRequestIds: [...skipRequestIds] },
				{ workerId: "agent-layer", now: new Date(), leaseMs: 30_000 },
			);
			if (!request) return consumed;

			// Block the run if its harness account, network, or agent scope is paused.
			let harnessType = "unknown";
			try {
				const runConfig = await readAgentRunConfig(db, request.agentId);
				harnessType = runConfig.harnessType ?? "unknown";
			} catch (_err) {
				// DB unavailable: proceed without scope check rather than stalling the drain
			}
			const requestScopes = [
				`account:${harnessType}`,
				"network:runner",
				`network:provider:${harnessType}`,
				`agent:${request.agentId}`,
			] as const;
			const allowed = pausedScopes.checkAndOpenProbe(requestScopes, request.id);
			if (!allowed) {
				if (request.claimToken) {
					await ports.sessionRequests.releaseClaim(db, request.id, request.claimToken);
				}
				skipAgentIds.add(request.agentId);
				continue;
			}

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
				// Admission failure: probe was opened but run never started — release so next drain can probe.
				pausedScopes.releaseProbe(request.id);
				// Released requests are retried on the next wake. A busy folder doesn't hold other jobs.
				if (error instanceof ConcurrencyLimitError) skipRequestIds.add(request.id);
				else if (failure.code === "CONCURRENCY_LIMIT") skipAgentIds.add(request.agentId);
				else if (failure.code === "NO_ELIGIBLE_HARNESS") {
					// Pause the agent scope for 1 hour so this doesn't retry every second.
					const scope = `agent:${request.agentId}`;
					pausedScopes.pause(scope, AGENT_BACKOFF_MS, request.agentId);
					skipAgentIds.add(request.agentId);
					const entry = pausedScopes.get(scope);
					if (entry && !entry.noticeSent) {
						entry.noticeSent = true;
						ports.agentNotify?.accountTrouble(
							request.agentId,
							"No agent program is signed in. Open Agent programs on your profile page to set one up.",
						);
					}
				}
			}
		}
	}

	// Retry orchestration: subscribe to session_ended and re-queue or permanently fail.
	const unsubRetry = eventBus.on("session_ended", (event) => {
		if (event.outcome !== "crashed" && event.outcome !== "not_returned") {
			// Success: clear agent scope unconditionally; clear probed account/network scopes.
			pausedScopes.delete(`agent:${event.agentId}`);
			if (event.requestId) {
				pausedScopes.probeSucceeded(event.requestId, event.harnessType ?? undefined);
			}
			return;
		}
		if (!event.requestId) return;
		const { requestId, agentId, sourceKind, sourceId, taskId } = event;
		if (!(sourceKind && sourceId)) return;

		void (async () => {
			const request = await ports.sessionRequests.findSessionRequest(db, {
				by: "id",
				requestId,
			});
			if (!request) return;

			// Prefer the message carried on the event (available immediately,
			// no extra DB round-trip); fall back to the request row for
			// pre-admission failures where the event carries no message.
			const resolvedErrorMessage = event.errorMessage ?? request.errorMessage ?? undefined;
			const { kind, networkSubkind } = classifyRunFailure({
				outcome: event.outcome as "crashed" | "not_returned",
				errorName: request.errorCode ?? undefined,
				errorMessage: resolvedErrorMessage,
			});

			// account or rate_limit — pause the account scope, never give up
			if (kind === "account" || kind === "rate_limit") {
				// Use the actual harness that ran (from event); fall back to configured harness.
				const ht =
					event.harnessType ??
					(await readAgentRunConfig(db, agentId).then(
						(c) => c.harnessType ?? "unknown",
						() => "unknown",
					));
				const scope = `account:${ht}`;
				const backoffMs =
					ACCOUNT_BACKOFF_MS[Math.min(request.attemptCount, ACCOUNT_BACKOFF_MS.length - 1)] ??
					300_000;
				// pause resets the probe on this scope; release any probes on other scopes this request opened
				pausedScopes.pause(scope, backoffMs, agentId);
				pausedScopes.releaseProbe(requestId);
				await ports.sessionRequests.requeueRun(db, request, { backoffMs });
				if (kind === "account") {
					const entry = pausedScopes.get(scope);
					if (entry && !entry.noticeSent) {
						entry.noticeSent = true;
						ports.agentNotify?.accountTrouble(
							agentId,
							sessionFailureReason("crashed", request.errorCode, resolvedErrorMessage) ??
								"unknown reason",
						);
					}
				}
				return;
			}

			// network — pause runner or provider scope, never give up
			if (kind === "network") {
				const ht = event.harnessType;
				const scope =
					networkSubkind === "provider" && ht ? `network:provider:${ht}` : "network:runner";
				const backoffMs =
					NETWORK_BACKOFF_MS[Math.min(request.attemptCount, NETWORK_BACKOFF_MS.length - 1)] ??
					300_000;
				pausedScopes.pause(scope, backoffMs, agentId);
				pausedScopes.releaseProbe(requestId);
				await ports.sessionRequests.requeueRun(db, request, { backoffMs });
				return;
			}

			// @lore: request.streamId not streamId — session_ended event's streamId is the session UUID; request.streamId is the thread stream id the runner posts notes to
			const requestStreamId = request.streamId;
			const requestThreadId = requestStreamId.startsWith("thread:")
				? requestStreamId.slice("thread:".length)
				: null;

			// agent — pause that agent, post one note in the conversation
			if (kind === "agent") {
				const scope = `agent:${agentId}`;
				pausedScopes.pause(scope, AGENT_BACKOFF_MS, agentId);
				pausedScopes.releaseProbe(requestId);
				await ports.sessionRequests.requeueRun(db, request, {
					backoffMs: AGENT_BACKOFF_MS,
				});
				const entry = pausedScopes.get(scope);
				if (entry && !entry.noticeSent) {
					entry.noticeSent = true;
					eventBus.emit({
						type: "run_failed_permanently",
						streamId: requestStreamId,
						agentId,
						sourceKind,
						sourceId,
						threadId: requestThreadId,
						taskId: taskId ?? null,
						failureReason:
							sessionFailureReason("crashed", request.errorCode, resolvedErrorMessage) ??
							"unknown reason",
						timestamp: Date.now(),
					});
				}
				return;
			}

			// not_returned — retry once, then note
			if (kind === "not_returned") {
				// No scope paused: release any probes this request opened
				pausedScopes.releaseProbe(requestId);
				if (request.attemptCount >= 1) {
					await reportGiveUp(ports, request, "It ran but did not finish. I stopped retrying.");
					eventBus.emit({
						type: "run_failed_permanently",
						streamId: requestStreamId,
						agentId,
						sourceKind,
						sourceId,
						threadId: requestThreadId,
						taskId: taskId ?? null,
						failureReason: "It ran but did not finish. I stopped retrying.",
						timestamp: Date.now(),
					});
					return;
				}
				await ports.sessionRequests.requeueRun(db, request, {
					backoffMs: NOT_RETURNED_BACKOFF_MS,
				});
				return;
			}

			// run — same error twice in a row, context_too_large, or ≥ max attempts → note
			// No scope paused: release any probes this request opened
			pausedScopes.releaseProbe(requestId);
			const prevError = request.previousError ?? undefined;
			const sameErrorTwice = prevError !== undefined && prevError === resolvedErrorMessage;
			if (
				sameErrorTwice ||
				isRunNoRetry(resolvedErrorMessage) ||
				request.attemptCount >= RUN_GIVE_UP_AFTER
			) {
				await reportGiveUp(
					ports,
					request,
					sessionFailureReason("crashed", request.errorCode, resolvedErrorMessage) ??
						"unknown reason",
				);
				eventBus.emit({
					type: "run_failed_permanently",
					streamId: requestStreamId,
					agentId,
					sourceKind,
					sourceId,
					threadId: requestThreadId,
					taskId: taskId ?? null,
					failureReason:
						sessionFailureReason("crashed", request.errorCode, resolvedErrorMessage) ??
						"unknown reason",
					timestamp: Date.now(),
				});
				return;
			}
			const backoffMs =
				RUN_BACKOFF_MS[Math.min(request.attemptCount, RUN_BACKOFF_MS.length - 1)] ?? 600_000;
			await ports.sessionRequests.requeueRun(db, request, {
				backoffMs,
				previousError: resolvedErrorMessage,
			});
		})().catch((error: unknown) => {
			logger.error("Could not record retry or give-up", {
				requestId,
				sessionId: event.sessionId,
				errorMessage: error instanceof Error ? error.message : String(error),
			});
		});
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
			if (runtime) await drainAgentSessionRequests();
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

	// Send a network notice for each paused network scope after 2 min.
	// Covers both network:runner (server unreachable) and network:provider:<ht> (provider unreachable).
	function checkNetworkNotice(): void {
		for (const [key, entry] of pausedScopes.entries()) {
			if (!key.startsWith("network:") || entry.noticeSent) continue;
			if (Date.now() - entry.firstPausedAt < NETWORK_NOTICE_AFTER_MS) continue;
			entry.noticeSent = true;
			const notice = key.startsWith("network:provider:")
				? "The AI provider is unreachable. Agent runs are paused and will resume when the provider is restored."
				: "The server is unreachable. Agent runs are paused and will resume when the connection is restored.";
			ports.agentNotify?.accountTrouble(entry.triggerAgentId, notice);
		}
	}

	// The 1-second poll is the drain trigger and covers process-death recovery.
	const timer = setInterval(() => {
		checkNetworkNotice();
		void wake();
	}, 1_000);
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

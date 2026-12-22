import { randomUUID } from "node:crypto";
import { createLogger } from "@hyperidle/diagnostics";
import type {
	BakedAgentRunnableConfig,
	BakedContextBundle,
	BakedSessionResumeRequest,
	ServerSessionOutcome,
} from "@hyperidle/domain-model";
import {
	type AgentSessionSourceCorrelation,
	type AgentSessionSourceKind,
	agentSessionRequestInputSchema,
} from "@hyperidle/domain-model";
import type { ConversationMessage, SessionMetrics } from "@hyperidle/harness-protocol";
import { type AgentSessionRequest, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { and, eq } from "drizzle-orm";
import { createContextAssembler } from "./context.js";
import type {
	AdmittedRun,
	HarnessPortDeps,
	RunContextBundle,
	RunOptions,
	RunResult,
	RuntimeDeps,
	RuntimePorts,
} from "./contracts.js";
import {
	ConcurrencyLimitError,
	PoolAtCapacityError,
	TargetAgentNotRunnableError,
} from "./errors.js";
import { createProvisioner } from "./provisioner.js";

/**
 * Maps a session outcome and error info to a short human-readable failure reason.
 * Used by both the server session report and the chat-note failureReason so both say the same thing.
 * Returns null for successful outcomes (completed, stopped).
 */
export function sessionFailureReason(
	outcome: string,
	errorCode: string | null | undefined,
	errorMessage: string | null | undefined,
): string | null {
	if (outcome === "completed" || outcome === "stopped") return null;
	if (outcome === "not_returned") return "It ran but did not finish.";
	const msg = errorMessage ?? errorCode ?? null;
	if (!msg) return null;
	return msg.length > 120 ? `${msg.slice(0, 120)}…` : msg;
}

function runnerOutcomeToServer(
	outcome: "completed" | "crashed" | "stopped" | "not_returned",
): ServerSessionOutcome {
	if (outcome === "completed") return "completed";
	if (outcome === "stopped") return "stopped";
	return "failed";
}

function metricsToTokensJson(metrics: SessionMetrics | undefined): string | null {
	if (!metrics) return null;
	const { inputTokens, outputTokens, cachedInputTokens, cacheCreationInputTokens } = metrics;
	if (!(inputTokens || outputTokens)) return null;
	return JSON.stringify({
		input: inputTokens ?? 0,
		output: outputTokens ?? 0,
		...(cachedInputTokens ? { cachedInput: cachedInputTokens } : {}),
		...(cacheCreationInputTokens ? { cacheCreationInput: cacheCreationInputTokens } : {}),
	});
}

async function readSessionNotes(db: RunnerDb, sessionId: string): Promise<string | null> {
	const [row] = await db
		.select({ notes: sessions.notes })
		.from(sessions)
		.where(eq(sessions.id, sessionId))
		.limit(1);
	return row?.notes ?? null;
}

const logger = createLogger({ pkg: "run-orchestration.runtime" });
const LOST_REQUEST_CUSTODY = "Lost request custody before admission:";

type RuntimeProvisionDeps = HarnessPortDeps<RunnerDb>;
type ExecutionPorts = Omit<RuntimePorts, "sessionProvisioner"> & {
	readonly sessionProvisioner: NonNullable<RuntimePorts["sessionProvisioner"]>;
};

function admitOnlyWithRequestLease(
	db: RunnerDb,
	input: { requestId: string; claimToken: string; now?: Date },
	ports: ExecutionPorts,
): Promise<boolean> {
	return ports.sessionRequests.findSessionRequest(db, {
		by: "claimActive",
		requestId: input.requestId,
		claimToken: input.claimToken,
		now: input.now ?? new Date(),
	}) as Promise<boolean>;
}

async function reserveOrAdoptSession(
	db: RunnerDb,
	input: { requestId: string; claimToken: string },
	ports: ExecutionPorts,
): Promise<{ adopted: boolean; sessionId: string }> {
	if (!(await admitOnlyWithRequestLease(db, input, ports))) {
		throw new Error(`${LOST_REQUEST_CUSTODY} ${input.requestId}`);
	}
	const [existing] = await db
		.select()
		.from(sessions)
		.where(eq(sessions.requestId, input.requestId))
		.limit(1);
	if (existing) return { adopted: true, sessionId: existing.id };
	const request = await ports.sessionRequests.findSessionRequest(db, {
		by: "id",
		requestId: input.requestId,
	});
	if (!request) {
		throw new Error(`Unknown agent session request ${input.requestId}`);
	}
	const agentId = request.agentId;
	const now = new Date().toISOString();
	const sessionId = randomUUID();
	await db.insert(sessions).values({
		id: sessionId,
		requestId: input.requestId,
		taskId: request.taskId ?? null,
		agentId,
		modelTier: "fast",
		startedAt: now,
		state: "active",
		sourceKind: request.sourceKind,
		sourceId: request.sourceId,
		sourceCorrelationJson: request.sourceCorrelationJson,
	});
	const [winner] = await db
		.select()
		.from(sessions)
		.where(eq(sessions.requestId, input.requestId))
		.limit(1);
	if (!winner) throw new Error(`Failed to reserve session for ${input.requestId}`);
	return { adopted: true, sessionId: winner.id };
}

/**
 * Close out the session `reserveOrAdoptSession` reserved for a request whose
 * admission then failed. CAS'd on `state:"active"` (the same guard
 * `start-runtime.ts`'s boot sweep uses) so a concurrent legitimate end wins
 * and this becomes a no-op rather than clobbering it.
 */
async function endReservedSessionAfterFailedAdmission(
	db: RunnerDb,
	requestId: string,
): Promise<void> {
	await db
		.update(sessions)
		.set({ state: "crashed", outcome: "crashed", endedAt: new Date().toISOString() })
		.where(and(eq(sessions.requestId, requestId), eq(sessions.state, "active")));
}

function parseCorrelation(request: AgentSessionRequest): AgentSessionSourceCorrelation {
	const parsed = JSON.parse(request.sourceCorrelationJson) as AgentSessionSourceCorrelation;
	agentSessionRequestInputSchema.parse({
		sourceKind: request.sourceKind,
		sourceId: request.sourceId,
		streamId: request.streamId,
		taskId: request.taskId,
		agentId: request.agentId,
		teamId: request.teamId ?? undefined,
		userId: request.userId ?? undefined,
		promptMode: request.promptMode,
		idempotencyKey: request.idempotencyKey,
		payloadJson: request.payloadJson ?? undefined,
		sourceCorrelation: parsed,
	});
	return parsed;
}

function parseBakedResume(request: AgentSessionRequest): BakedSessionResumeRequest | undefined {
	if (!request.payloadJson) return undefined;
	const payload = JSON.parse(request.payloadJson) as { resume?: BakedSessionResumeRequest };
	return payload?.resume;
}

function parseBakedContextBundle(request: AgentSessionRequest): BakedContextBundle | undefined {
	if (!request.payloadJson) return undefined;
	const payload = JSON.parse(request.payloadJson) as unknown;
	if (!payload || typeof payload !== "object" || !("contextBundle" in payload)) return undefined;
	return (payload as { contextBundle?: BakedContextBundle }).contextBundle;
}

/** Baked agent config carries only kind/status/role/teamId; model override is read live from agent_run_config. */
function parseBakedAgentConfig(request: AgentSessionRequest): BakedAgentRunnableConfig | undefined {
	if (!request.payloadJson) return undefined;
	const payload = JSON.parse(request.payloadJson) as unknown;
	if (!payload || typeof payload !== "object" || !("agentConfig" in payload)) return undefined;
	return (payload as { agentConfig?: BakedAgentRunnableConfig }).agentConfig;
}

export function extractCallingThreadId(payloadJson: string | null | undefined): string | null {
	if (!payloadJson) return null;
	try {
		const payload = JSON.parse(payloadJson) as unknown;
		if (!payload || typeof payload !== "object" || !("callingThreadId" in payload)) return null;
		const v = (payload as { callingThreadId?: unknown }).callingThreadId;
		return typeof v === "string" ? v : null;
	} catch {
		return null;
	}
}

function extractShareRepoOf(
	payloadJson: string | null | undefined,
): { readonly taskId: string; readonly agentId: string } | undefined {
	if (!payloadJson) return undefined;
	const v = (
		JSON.parse(payloadJson) as { shareRepoOf?: { taskId?: unknown; agentId?: unknown } } | null
	)?.shareRepoOf;
	return typeof v?.taskId === "string" && typeof v.agentId === "string"
		? { taskId: v.taskId, agentId: v.agentId }
		: undefined;
}

/** One raw transcript row — matches `@hyperidle/conversation`'s `resolveAssistantTurnRequest`'s `BakedTranscriptRow`. */
interface BakedTranscriptRow {
	readonly senderId: string;
	readonly senderName?: string;
	readonly senderIsAgent?: boolean;
	readonly payload: string;
	readonly type: string;
}

function parseTaskExtras(request: AgentSessionRequest): {
	readonly taskNotes?: string;
	readonly taskReferences?: readonly string[];
} {
	if (!request.payloadJson) return {};
	const payload = JSON.parse(request.payloadJson) as unknown;
	if (!payload || typeof payload !== "object") return {};
	const rawNotes = (payload as { taskNotes?: unknown }).taskNotes;
	const rawRefs = (payload as { taskReferences?: unknown }).taskReferences;
	const taskNotes = typeof rawNotes === "string" && rawNotes.trim() ? rawNotes : undefined;
	const taskReferences = Array.isArray(rawRefs)
		? rawRefs.filter((ref): ref is string => typeof ref === "string" && ref.trim().length > 0)
		: undefined;
	return {
		...(taskNotes ? { taskNotes } : {}),
		...(taskReferences && taskReferences.length > 0 ? { taskReferences } : {}),
	};
}

/**
 * The session's baked raw transcript rows,
 * carried on `request.payloadJson` the same way `callingThreadId`/
 * `contextBundle`/`agentConfig` ride it. Absent for a session with no
 * transcript (every kind except `assistant_turn`, today).
 */
function parseBakedTranscript(
	request: AgentSessionRequest,
): readonly BakedTranscriptRow[] | undefined {
	if (!request.payloadJson) return undefined;
	const payload = JSON.parse(request.payloadJson) as unknown;
	if (!payload || typeof payload !== "object" || !("transcript" in payload)) return undefined;
	return (payload as { transcript?: readonly BakedTranscriptRow[] }).transcript;
}

/**
 * Maps transcript rows to generic chat messages. The mapping is pure
 * formatting (orchestration-side, not core-side). Generalized:
 * `assistantAgentId` becomes `agentId` — the session's own running agent,
 * not an assistant-specific concept — so a future non-assistant kind that
 * bakes a transcript gets the same generic mapping with no new branch.
 */
function mapTranscriptToMessages(
	rows: readonly BakedTranscriptRow[],
	agentId: string,
): ConversationMessage[] {
	const result: ConversationMessage[] = [];
	for (const row of rows) {
		if (row.type !== "plain") continue;

		let parsed: { text?: string; notice?: unknown; redacted?: boolean; format?: string } | null;
		try {
			parsed = JSON.parse(row.payload) as typeof parsed;
		} catch {
			continue;
		}
		if (!parsed || parsed.notice !== undefined || parsed.redacted || parsed.format === "html")
			continue;
		if (typeof parsed.text !== "string" || parsed.text.trim() === "") continue;

		const role: "user" | "assistant" = row.senderId === agentId ? "assistant" : "user";
		// In a conversation with several people and agents, each line names its author and the
		// handle (`@<id>`) that reaches them, so an agent can answer the one who asked.
		const alreadyLabeled =
			(row.senderName && parsed.text.startsWith(`${row.senderName} (@${row.senderId}`)) ||
			parsed.text.startsWith(`@${row.senderId} `);
		const content =
			role === "user" && !alreadyLabeled
				? `${authorLabel(row.senderName, row.senderId, row.senderIsAgent)} ${parsed.text}`
				: parsed.text;
		result.push({ role, content });
	}
	return result;
}

/** "Name (@id, person|agent):" — how a conversation line names its author for an agent. */
function authorLabel(name: string | undefined, id: string, isAgent?: boolean): string {
	const kind = isAgent === undefined ? "" : isAgent ? ", agent" : ", person";
	if (name) return `${name} (@${id}${kind}):`;
	return kind ? `@${id} (${kind.slice(2)}):` : `@${id}:`;
}

async function ensureClaimedRequest(
	db: RunnerDb,
	request: AgentSessionRequest,
	options: Extract<RunOptions, { mode: "durable" }>,
	ports: ExecutionPorts,
): Promise<AgentSessionRequest> {
	void ports;
	if (request.status === "claimed") return request;
	if (request.status !== "pending") {
		throw new Error(`Agent session request ${request.id} is not claimable (${request.status})`);
	}
	const claimed = await ports.sessionRequests.claimSessionRequest(
		db,
		{ id: request.id },
		{
			workerId: options.workerId ?? "local-runtime",
			...(options.claim ?? { now: new Date(), leaseMs: 30_000 }),
		},
	);
	if (!claimed) {
		throw new Error(`Agent session request ${request.id} was already claimed`);
	}
	return claimed;
}

/**
 * A PRE-admission failure in `runClaimedRequest` — a deactivated agent or a hard infra failure
 * before the session started running — is told to core so the people waiting hear of it.
 */
function reportPreAdmissionProvisioningFailure(
	deps: RuntimeProvisionDeps,
	request: AgentSessionRequest,
	err: unknown,
): void {
	const failureCode =
		err instanceof TargetAgentNotRunnableError
			? "TARGET_AGENT_NOT_RUNNABLE"
			: "PROVISIONING_FAILED";
	deps.eventBus.emit({
		type: "agent_run_admission_failed",
		streamId: request.streamId,
		agentId: request.agentId,
		sourceKind: request.sourceKind as AgentSessionSourceKind,
		sourceId: request.sourceId,
		threadId: extractCallingThreadId(request.payloadJson),
		taskId: request.taskId ?? null,
		failureCode,
		...(failureCode === "PROVISIONING_FAILED"
			? { errorMessage: err instanceof Error ? err.message : String(err) }
			: {}),
		timestamp: Date.now(),
	});
}

async function runClaimedRequest(
	deps: RuntimeProvisionDeps,
	request: AgentSessionRequest,
	provisionParams: RunContextBundle,
	ports: ExecutionPorts,
	options: Pick<Extract<RunOptions, { mode: "durable" }>, "completion">,
): Promise<RunResult> {
	let admitted: AdmittedRun | null = null;
	let reservedSessionId: string | null = null;
	// @lore: effectiveServerSessionId — first attempt uses its own session UUID; retry rows carry serverSessionId so all attempts report to the same server session.
	let effectiveServerSessionId: string | null = request.serverSessionId ?? null;
	try {
		if (
			!(
				request.claimToken &&
				(await ports.sessionRequests.renewClaim(deps.db, request.id, request.claimToken, {
					now: new Date(),
					leaseMs: 30_000,
				}))
			)
		) {
			throw new Error(`${LOST_REQUEST_CUSTODY} ${request.id}`);
		}
		const reserved = await reserveOrAdoptSession(
			deps.db,
			{ requestId: request.id, claimToken: request.claimToken },
			ports,
		);
		reservedSessionId = reserved.sessionId;
		if (!effectiveServerSessionId) {
			effectiveServerSessionId = reservedSessionId;
		}
		await ports.sessionReporter?.report({
			agentId: request.agentId,
			sessionId: effectiveServerSessionId,
			taskId: request.taskId ?? null,
			threadId: extractCallingThreadId(request.payloadJson),
			state: "queued",
		});
		admitted = await ports.sessionProvisioner.admitSession(deps, provisionParams);
		try {
			await ports.sessionRequests.transitionSessionRequest(deps.db, {
				to: "running",
				requestId: request.id,
				sessionId: admitted.sessionId,
				claimToken: request.claimToken,
			});
			await ports.sessionReporter?.report({
				agentId: request.agentId,
				sessionId: effectiveServerSessionId,
				taskId: request.taskId ?? null,
				threadId: extractCallingThreadId(request.payloadJson),
				state: "running",
			});
		} catch (error) {
			admitted.releaseSlot?.();
			await endReservedSessionAfterFailedAdmission(deps.db, request.id);
			throw error;
		}
		if (options.completion === "admit") {
			// Captured before the detached async block so closure sees it even after the outer scope ends.
			const capturedServerSessionId = effectiveServerSessionId;
			const capturedAdmitted = admitted;
			let signalStarted!: () => void;
			const started = new Promise<void>((resolve) => {
				signalStarted = resolve;
			});
			void ports.sessionProvisioner
				.runSession(deps, provisionParams, admitted, signalStarted)
				.then(async (result) => {
					const serverOutcome = runnerOutcomeToServer(result.outcome);
					if (serverOutcome !== "failed") {
						const notes = await readSessionNotes(deps.db, capturedAdmitted.sessionId);
						await ports.sessionReporter?.report({
							agentId: request.agentId,
							sessionId: capturedServerSessionId,
							taskId: request.taskId ?? null,
							threadId: extractCallingThreadId(request.payloadJson),
							state: "ended",
							outcome: serverOutcome,
							handoverNotes: notes,
							tokensJson: metricsToTokensJson(result.metrics),
							...(sessionFailureReason(result.outcome, null, result.errorMessage) !== null
								? {
										failureReason: sessionFailureReason(result.outcome, null, result.errorMessage),
									}
								: {}),
						});
					} else {
						// Crash: leave session in "queued" so the retry banner shows as waiting;
						// include tokens so the task accumulates usage across retried attempts.
						await ports.sessionReporter?.report({
							agentId: request.agentId,
							sessionId: capturedServerSessionId,
							taskId: request.taskId ?? null,
							threadId: extractCallingThreadId(request.payloadJson),
							state: "queued",
							tokensJson: metricsToTokensJson(result.metrics),
						});
					}
					await ports.sessionLifecycle.transitionAgentRunLifecycle(deps.db, deps.eventBus, {
						requestId: request.id,
						state: "completed",
						sessionId: admitted?.sessionId,
						...(result.errorMessage ? { errorMessage: result.errorMessage } : {}),
					});
				})
				.catch(async (err) => {
					const errorMessage = err instanceof Error ? err.message : String(err);
					logger.error("Detached run failed", {
						agentId: request.agentId,
						requestId: request.id,
						sessionId: admitted?.sessionId,
						errorName: err instanceof Error ? err.name : typeof err,
						errorMessage,
					});
					// Leave session in "queued"; event listener reports "ended" on give-up.
					await ports.sessionReporter?.report({
						agentId: request.agentId,
						sessionId: capturedServerSessionId,
						taskId: request.taskId ?? null,
						threadId: extractCallingThreadId(request.payloadJson),
						state: "queued",
					});
					let crashEmitted = false;
					try {
						crashEmitted = await ports.sessionLifecycle.crashSession(
							deps.db,
							deps.eventBus,
							capturedAdmitted.sessionContext,
							errorMessage,
						);
					} catch (crashErr) {
						logger.warn("Could not mark detached session as crashed", {
							requestId: request.id,
							sessionId: capturedAdmitted.sessionId,
							errorMessage: crashErr instanceof Error ? crashErr.message : String(crashErr),
						});
					}
					// @lore: detached-runtime failure — single terminal writer for ONE transition (CAS + inbox); double-write loses inbox row when second CAS matches zero rows
					try {
						await ports.sessionLifecycle.transitionAgentRunLifecycle(deps.db, deps.eventBus, {
							requestId: request.id,
							state: "failed",
							sessionId: admitted?.sessionId,
							failureCode: err instanceof Error ? err.name : "Error",
							errorMessage,
						});
					} catch (transitionErr) {
						// Say so rather than swallowing it: the run already failed, and this
						// was the attempt to record that. Losing it silently would leave the
						// request looking un-terminated with no trace of why.
						logger.warn("Could not record terminal failure", {
							requestId: request.id,
							errorMessage:
								transitionErr instanceof Error ? transitionErr.message : String(transitionErr),
						});
					}
					if (!crashEmitted) {
						deps.eventBus.emit({
							type: "session_ended",
							streamId: capturedAdmitted.sessionId,
							sessionId: capturedAdmitted.sessionId,
							agentId: request.agentId,
							taskId: request.taskId ?? null,
							requestId: request.id,
							sourceKind: request.sourceKind as AgentSessionSourceKind,
							sourceId: request.sourceId,
							timestamp: Date.now(),
							outcome: "crashed",
							...(errorMessage ? { errorMessage } : {}),
						});
					}
				})
				.finally(() => {
					signalStarted();
				});
			await started;
			return { mode: "admitted", sessionId: admitted.sessionId };
		}
		const result = await ports.sessionProvisioner.runSession(
			deps,
			provisionParams,
			admitted,
			deps.onHarnessStarted,
		);
		const notes = await readSessionNotes(deps.db, admitted.sessionId);
		await ports.sessionReporter?.report({
			agentId: request.agentId,
			sessionId: effectiveServerSessionId,
			taskId: request.taskId ?? null,
			threadId: extractCallingThreadId(request.payloadJson),
			state: "ended",
			outcome: runnerOutcomeToServer(result.outcome),
			handoverNotes: notes,
			tokensJson: metricsToTokensJson(result.metrics),
			...(sessionFailureReason(result.outcome, null, result.errorMessage) !== null
				? { failureReason: sessionFailureReason(result.outcome, null, result.errorMessage) }
				: {}),
		});
		await ports.sessionLifecycle.transitionAgentRunLifecycle(deps.db, deps.eventBus, {
			requestId: request.id,
			state: "completed",
			sessionId: admitted.sessionId,
			...(result.errorMessage ? { errorMessage: result.errorMessage } : {}),
		});
		return { mode: "completed", ...result };
	} catch (err) {
		if (err instanceof ConcurrencyLimitError || err instanceof PoolAtCapacityError) {
			await endReservedSessionAfterFailedAdmission(deps.db, request.id);
			if (request.claimToken) {
				await ports.sessionRequests.releaseClaim(deps.db, request.id, request.claimToken);
			}
			// @lore: thread nudge on bounce — emit after releaseClaim resolves; the thread page re-fetches and shows the waiting-line for the re-queued request
			if (request.streamId.startsWith("thread:")) {
				deps.eventBus.emit({
					type: "session_request_queued",
					streamId: request.streamId,
					timestamp: Date.now(),
				});
			}
			throw err;
		}
		if (err instanceof Error && err.message === `${LOST_REQUEST_CUSTODY} ${request.id}`) {
			// An expired lease also loses custody. Only a confirmed cancellation skips failure handling.
			const current = await ports.sessionRequests
				.findSessionRequest(deps.db, { by: "id", requestId: request.id })
				.catch(() => undefined);
			if (current?.status === "cancelled") {
				logger.info("Run cancelled before admission", {
					requestId: request.id,
					agentId: request.agentId,
				});
				throw err;
			}
		}
		logger.error("Agent run failed", {
			requestId: request.id,
			sourceKind: request.sourceKind,
			sourceId: request.sourceId,
			agentId: request.agentId,
			phase: admitted ? "post-admission" : "pre-admission",
			// Spelled out rather than passing `err`: an Error has no enumerable
			// own properties, so it JSON-serializes to `{}` and the log line says
			// a run failed without ever saying why — the same silence this whole
			// change exists to remove.
			errorName: err instanceof Error ? err.name : typeof err,
			errorMessage: err instanceof Error ? err.message : String(err),
			stack: err instanceof Error ? err.stack : undefined,
		});
		// `reserveOrAdoptSession` inserts the session row BEFORE `admitSession`
		// runs, so a pre-admission throw leaves an `active` session behind with
		// no runtime attached to it. Nothing else ends it: the detached-runtime
		// `crashSession` below only fires once `admitted` is set. Without this the
		// agent shows as working forever on failed work, and the phantom `active`
		// row counts against its concurrency limit, refusing the next run.
		if (!admitted) {
			await endReservedSessionAfterFailedAdmission(deps.db, request.id);
		}
		if (effectiveServerSessionId) {
			if (!admitted) {
				// Pre-admission: nothing ran, report terminal failure immediately.
				await ports.sessionReporter?.report({
					agentId: request.agentId,
					sessionId: effectiveServerSessionId,
					taskId: request.taskId ?? null,
					threadId: extractCallingThreadId(request.payloadJson),
					state: "ended",
					outcome: "failed",
					failureReason: err instanceof Error ? err.message : String(err),
				});
			} else {
				// Post-admission crash: event listener reports "ended" when retries are exhausted.
				await ports.sessionReporter?.report({
					agentId: request.agentId,
					sessionId: effectiveServerSessionId,
					taskId: request.taskId ?? null,
					threadId: extractCallingThreadId(request.payloadJson),
					state: "queued",
				});
			}
		}
		// @lore: catch precondition — admitted=set → post-admission CAS (running+sessionId); null → pre-admission CAS (claimToken); running CAS zero rows before it
		await ports.sessionLifecycle.transitionAgentRunLifecycle(deps.db, deps.eventBus, {
			requestId: request.id,
			state: "failed",
			sessionId: admitted?.sessionId,
			claimToken: admitted ? undefined : (request.claimToken ?? undefined),
			failureCode: err instanceof Error ? err.name : "Error",
			errorMessage: err instanceof Error ? err.message : String(err),
		});
		// A POST-admission failure (a session actually started, then crashed)
		// is NOT a provisioning failure — the `transitionAgentRunLifecycle`
		// call above already covers that via the existing post-session
		// channel, so only a PRE-admission failure reports here.
		if (!admitted) {
			reportPreAdmissionProvisioningFailure(deps, request, err);
		}
		throw err;
	}
}

async function consumeAgentSessionRequest(
	deps: RuntimeProvisionDeps,
	request: AgentSessionRequest,
	options: Extract<RunOptions, { mode: "durable" }>,
	ports: ExecutionPorts,
): Promise<RunResult> {
	const claimedRequest = await ensureClaimedRequest(deps.db, request, options, ports);
	const sourceCorrelation = parseCorrelation(claimedRequest);
	const contextBundle = parseBakedContextBundle(claimedRequest);
	const { taskNotes, taskReferences } = parseTaskExtras(claimedRequest);
	const agentConfig = parseBakedAgentConfig(claimedRequest);
	const callingThreadId = extractCallingThreadId(claimedRequest.payloadJson);
	const shareRepoOf = extractShareRepoOf(claimedRequest.payloadJson);
	const rawTranscript = parseBakedTranscript(claimedRequest);
	const transcript = rawTranscript
		? mapTranscriptToMessages(rawTranscript, claimedRequest.agentId)
		: undefined;
	const resume = parseBakedResume(claimedRequest);
	const provisionParams: RunContextBundle = {
		taskId: claimedRequest.taskId,
		agentId: claimedRequest.agentId,
		productId: claimedRequest.teamId ?? "task-free",
		...(options.modelTier ? { modelTier: options.modelTier } : {}),
		...(options.sessionWorkflow ? { sessionWorkflow: options.sessionWorkflow } : {}),
		...(contextBundle ? { contextBundle } : {}),
		...(taskNotes ? { taskNotes } : {}),
		...(taskReferences ? { taskReferences } : {}),
		...(agentConfig ? { agentConfig } : {}),
		...(callingThreadId ? { callingThreadId } : {}),
		...(transcript ? { transcript } : {}),
		...(resume ? { resume } : {}),
		...(shareRepoOf ? { shareRepoOf } : {}),
		requestContext: {
			requestId: claimedRequest.id,
			sourceKind: claimedRequest.sourceKind as AgentSessionSourceKind,
			sourceId: claimedRequest.sourceId,
			sourceCorrelation,
		},
	};
	return runClaimedRequest(deps, claimedRequest, provisionParams, ports, options);
}

/** Drive a durable, one-shot, or assembly-only run through one coherent boundary. */
export function runSession(deps: RuntimeDeps, options: RunOptions): Promise<RunResult> {
	if (options.mode === "assemble") {
		if ("assemble" in deps && typeof deps.assemble === "function") {
			return Promise.resolve(deps.assemble(options.input)).then((assembled) => ({
				mode: "assembled",
				context: assembled as Extract<RunResult, { mode: "assembled" }>["context"],
			}));
		}
		const context = createContextAssembler(deps.composition.context);
		return context
			.assembleAgentContext(options.input)
			.then((assembled) => ({ mode: "assembled", context: assembled }));
	}
	if (!(deps.runtime || deps.ports?.sessionProvisioner)) {
		throw new Error("Executable run mode requires harness runtime dependencies");
	}
	const runtime = (deps.runtime ?? deps) as RuntimeProvisionDeps;
	const provisionerComposition = deps.composition?.provisioner;
	if (!(provisionerComposition || deps.ports?.sessionProvisioner)) {
		throw new Error("Executable run mode requires provisioner composition");
	}
	if (options.mode === "durable" && !deps.ports) {
		throw new Error("Durable run mode requires orchestration ports");
	}
	const basePorts = deps.ports;
	let executionProvisioner = basePorts?.sessionProvisioner;
	if (!executionProvisioner) {
		if (!provisionerComposition) throw new Error("Missing provisioner composition");
		const provisioner = createProvisioner({
			...provisionerComposition,
			contextAssembly: createContextAssembler(deps.composition.context),
		});
		executionProvisioner = { admitSession: provisioner.admit, runSession: provisioner.run };
	}
	const ports: ExecutionPorts = {
		...(basePorts ?? ({} as RuntimePorts)),
		sessionProvisioner: executionProvisioner,
	};
	if (options.mode === "durable") {
		return consumeAgentSessionRequest(runtime, options.request, options, ports);
	}
	return (async () => {
		const admitted = await ports.sessionProvisioner.admitSession(runtime, options.input);
		if (options.completion === "admit") {
			void ports.sessionProvisioner
				.runSession(runtime, options.input, admitted, runtime.onHarnessStarted)
				.catch((err: unknown) => {
					logger.error("One-shot admitted run failed", {
						sessionId: admitted.sessionId,
						errorName: err instanceof Error ? err.name : typeof err,
						errorMessage: err instanceof Error ? err.message : String(err),
					});
				});
			return { mode: "admitted", sessionId: admitted.sessionId };
		}
		const result = await ports.sessionProvisioner.runSession(
			runtime,
			options.input,
			admitted,
			runtime.onHarnessStarted,
		);
		return { mode: "completed", ...result };
	})();
}

import { randomUUID } from "node:crypto";
import type {
	AgentSessionRequestInput,
	AgentSessionSourceCorrelation,
	AgentSessionSourceKind,
	BakedAgentRunnableConfig,
	BakedContextBundle,
	BakedSessionResumeRequest,
} from "@hyperidle/domain-model";
import { agentSessionRequestInputSchema } from "@hyperidle/domain-model";
import {
	type AgentSessionRequest,
	agentSessionRequests,
	type RunnerDb,
	type RunnerWriteExecutor,
} from "@hyperidle/runner-db";
import { and, asc, eq, gt, inArray, isNull, lt, lte, notInArray, or, sql } from "drizzle-orm";

type TerminalInput =
	| {
			readonly requestId: string;
			readonly precondition: "running";
			readonly sessionId: string;
			readonly state: "completed" | "failed" | "cancelled";
			readonly failureCode?: string;
			readonly errorMessage?: string;
			readonly requireNoTerminationReason?: boolean;
	  }
	| {
			readonly requestId: string;
			readonly precondition: "claimed";
			readonly claimToken: string;
			readonly state: "failed";
			readonly failureCode?: string;
			readonly errorMessage?: string;
	  };

function nowIso() {
	return /* @__PURE__ */ new Date().toISOString();
}
async function findRequestSessionInternal(db: RunnerDb, sessionId: string) {
	const [row] = await db
		.select({ id: agentSessionRequests.id })
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.sessionId, sessionId))
		.limit(1);
	return row;
}
async function findRequestIdInternal(db: RunnerDb, requestId: string) {
	const [row] = await db
		.select()
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, requestId))
		.limit(1);
	return row;
}
function listRequestsSourceInternal(
	db: RunnerDb,
	sourceKind: AgentSessionSourceKind,
	sourceId: string,
) {
	return db
		.select()
		.from(agentSessionRequests)
		.where(
			and(
				eq(agentSessionRequests.sourceKind, sourceKind),
				eq(agentSessionRequests.sourceId, sourceId),
			),
		)
		.orderBy(asc(agentSessionRequests.createdAt), asc(agentSessionRequests.id));
}
function listRunningRequestsInternal(db: RunnerDb) {
	return db.select().from(agentSessionRequests).where(eq(agentSessionRequests.status, "running"));
}
function listPendingByStreamInternal(db: RunnerDb, streamId: string) {
	return db
		.select()
		.from(agentSessionRequests)
		.where(
			and(
				eq(agentSessionRequests.streamId, streamId),
				inArray(agentSessionRequests.status, ["pending", "claimed"]),
			),
		);
}
export function listPendingByStream(db: RunnerDb, streamId: string) {
	return listPendingByStreamInternal(db, streamId);
}

/** Cancel the runs still waiting to start on these tasks — one agent's, or everyone's — so a stop also stops what has not begun.
 * @lore: claimed rows are also cancelled; a drain-loop claim between inbox processing and this call must not proceed after task reassignment. */
export async function cancelPendingForTasks(
	db: RunnerDb,
	taskIds: readonly string[],
	now: string,
	agentId?: string,
): Promise<number> {
	if (taskIds.length === 0) return 0;
	const cancelled = await db
		.update(agentSessionRequests)
		.set({
			status: "cancelled",
			claimToken: null,
			claimExpiresAt: null,
			claimedBy: null,
			claimedAt: null,
			updatedAt: now,
		})
		.where(
			and(
				inArray(agentSessionRequests.taskId, [...taskIds]),
				inArray(agentSessionRequests.status, ["pending", "claimed"]),
				...(agentId ? [eq(agentSessionRequests.agentId, agentId)] : []),
			),
		)
		.returning({ id: agentSessionRequests.id });
	return cancelled.length;
}

/** Whether a run is waiting, starting or running on this stream — one place takes one turn at a time.
 * Rows in backoff (retryAfter in the future) are excluded: they cannot be claimed yet and must not hold the stream. */
export async function hasLiveRunOnStream(
	db: RunnerDb,
	agentId: string | undefined,
	streamId: string,
): Promise<boolean> {
	const now = new Date().toISOString();
	const [row] = await db
		.select({ id: agentSessionRequests.id })
		.from(agentSessionRequests)
		.where(
			and(
				agentId === undefined ? undefined : eq(agentSessionRequests.agentId, agentId),
				eq(agentSessionRequests.streamId, streamId),
				or(
					eq(agentSessionRequests.status, "running"),
					and(
						inArray(agentSessionRequests.status, ["pending", "claimed"]),
						or(isNull(agentSessionRequests.retryAfter), lte(agentSessionRequests.retryAfter, now)),
					),
				),
			),
		)
		.limit(1);
	return row !== undefined;
}

/** Cancel all pending and claimed requests for a given agent — called when the agent moves away (401). */
export async function cancelAllPendingForAgent(
	db: RunnerDb,
	agentId: string,
	now: string,
): Promise<number> {
	const cancelled = await db
		.update(agentSessionRequests)
		.set({
			status: "cancelled",
			claimToken: null,
			claimExpiresAt: null,
			claimedBy: null,
			claimedAt: null,
			updatedAt: now,
		})
		.where(
			and(
				eq(agentSessionRequests.agentId, agentId),
				inArray(agentSessionRequests.status, ["pending", "claimed"]),
			),
		)
		.returning({ id: agentSessionRequests.id });
	return cancelled.length;
}
/** Cancel queued retries and find the local attempt that can still stop its harness. */
export function stopRetryForSession(
	db: RunnerDb,
	agentId: string,
	serverSessionId: string,
	now: string,
): Promise<{ runningRow?: AgentSessionRequest; cancelledRetry?: AgentSessionRequest }> {
	const filter = and(
		eq(agentSessionRequests.agentId, agentId),
		or(
			eq(agentSessionRequests.serverSessionId, serverSessionId),
			eq(agentSessionRequests.sessionId, serverSessionId),
		),
	);
	const runningFilter = and(filter, eq(agentSessionRequests.status, "running"));
	return db.transaction(async (tx) => {
		// If a claim becomes running before cancellation wins, the update below can still stop it.
		const cancelled = await tx
			.update(agentSessionRequests)
			.set({
				status: "cancelled",
				claimToken: null,
				claimExpiresAt: null,
				claimedBy: null,
				claimedAt: null,
				updatedAt: now,
			})
			.where(and(filter, inArray(agentSessionRequests.status, ["pending", "claimed"])))
			.returning();
		const cancelledRetry = cancelled.find((row) => row.serverSessionId === serverSessionId);
		const [runningRow] = await tx
			.update(agentSessionRequests)
			.set({ terminationReason: "user_done", terminationRequestedAt: now, updatedAt: now })
			.where(and(runningFilter, isNull(agentSessionRequests.terminationReason)))
			.returning();
		if (runningRow || !cancelledRetry) return { runningRow, cancelledRetry };

		// An already stopping attempt still owns the final server report.
		const [stoppingRow] = await tx
			.select()
			.from(agentSessionRequests)
			.where(runningFilter)
			.limit(1);
		return { runningRow: stoppingRow, cancelledRetry };
	});
}

async function hasActiveRequestClaimInternal(
	db: RunnerDb,
	input: { readonly requestId: string; readonly claimToken: string; readonly now: Date },
) {
	const [owned] = await db
		.select({ id: agentSessionRequests.id })
		.from(agentSessionRequests)
		.where(
			and(
				eq(agentSessionRequests.id, input.requestId),
				eq(agentSessionRequests.status, "claimed"),
				eq(agentSessionRequests.claimToken, input.claimToken),
				gt(agentSessionRequests.claimExpiresAt, input.now.toISOString()),
			),
		)
		.limit(1);
	return Boolean(owned);
}
function insertRequestInternal(db: RunnerDb, parsed: AgentSessionRequestInput) {
	const ts = nowIso();
	const id = randomUUID();
	const values = {
		id,
		sourceKind: parsed.sourceKind,
		sourceId: parsed.sourceId,
		streamId: parsed.streamId,
		taskId: parsed.taskId ?? null,
		agentId: parsed.agentId,
		teamId: parsed.teamId ?? null,
		userId: parsed.userId ?? null,
		promptMode: parsed.promptMode,
		payloadJson: parsed.payloadJson ?? null,
		sourceCorrelationJson: JSON.stringify(parsed.sourceCorrelation),
		idempotencyKey: parsed.idempotencyKey,
		status: "pending",
		createdAt: ts,
		updatedAt: ts,
	};
	return insertIdempotentRequest(db, values, "Failed to create agent session request");
}

async function insertIdempotentRequest(
	db: RunnerDb,
	values: typeof agentSessionRequests.$inferInsert,
	conflictError: string,
): Promise<AgentSessionRequest> {
	const inserted = await db
		.insert(agentSessionRequests)
		.values(values)
		.onConflictDoNothing({
			target: [
				agentSessionRequests.sourceKind,
				agentSessionRequests.sourceId,
				agentSessionRequests.idempotencyKey,
			],
		})
		.returning();
	const row = inserted[0];
	if (row) return row;
	// Existing or raced insert already holds this idempotency key; return that row.
	const [existing] = await db
		.select()
		.from(agentSessionRequests)
		.where(
			and(
				eq(agentSessionRequests.sourceKind, values.sourceKind),
				eq(agentSessionRequests.sourceId, values.sourceId),
				eq(agentSessionRequests.idempotencyKey, values.idempotencyKey),
			),
		)
		.limit(1);
	if (!existing) throw new Error(conflictError);
	return existing;
}

async function claimNextRequestInternal(
	db: RunnerDb,
	workerId: string,
	skip: { readonly skipAgentIds?: readonly string[]; readonly skipRequestIds?: readonly string[] },
	options: Pick<ClaimOptions, "now" | "leaseMs">,
) {
	const now = options.now.toISOString();
	const candidates = await db
		.select()
		.from(agentSessionRequests)
		.where(
			and(
				or(
					eq(agentSessionRequests.status, "pending"),
					and(
						eq(agentSessionRequests.status, "claimed"),
						lt(agentSessionRequests.claimExpiresAt, now),
					),
				),
				// Skip rows whose retry window has not elapsed yet.
				or(isNull(agentSessionRequests.retryAfter), lte(agentSessionRequests.retryAfter, now)),
				skip.skipAgentIds?.length
					? notInArray(agentSessionRequests.agentId, [...skip.skipAgentIds])
					: undefined,
				skip.skipRequestIds?.length
					? notInArray(agentSessionRequests.id, [...skip.skipRequestIds])
					: undefined,
			),
		)
		.orderBy(asc(agentSessionRequests.createdAt))
		.limit(1);
	const candidate = candidates[0];
	if (!candidate) return null;
	return claimRequestIdInternal(db, candidate.id, workerId, options);
}
async function claimRequestIdInternal(
	db: RunnerDb,
	requestId: string,
	workerId: string,
	options: Pick<ClaimOptions, "now" | "leaseMs">,
) {
	const now = options.now.toISOString();
	const expires = new Date(options.now.getTime() + options.leaseMs).toISOString();
	const token = randomUUID();
	const [observed] = await db
		.select()
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, requestId))
		.limit(1);
	if (!observed) return null;
	const updated = await db
		.update(agentSessionRequests)
		.set({
			status: "claimed",
			claimedBy: workerId,
			claimedAt: now,
			claimExpiresAt: expires,
			claimToken: token,
			updatedAt: now,
		})
		.where(
			and(
				eq(agentSessionRequests.id, requestId),
				observed.status === "pending"
					? and(
							eq(agentSessionRequests.status, "pending"),
							eq(agentSessionRequests.updatedAt, observed.updatedAt),
						)
					: and(
							eq(agentSessionRequests.status, "claimed"),
							eq(agentSessionRequests.claimToken, observed.claimToken ?? ""),
							eq(agentSessionRequests.claimExpiresAt, observed.claimExpiresAt ?? ""),
							lt(agentSessionRequests.claimExpiresAt, now),
						),
			),
		)
		.returning();
	return updated[0] ?? null;
}
async function extendRequestClaimInternal(
	db: RunnerDb,
	input: Pick<ClaimOptions, "now" | "leaseMs"> & {
		readonly requestId: string;
		readonly claimToken: string;
	},
) {
	const expires = new Date(input.now.getTime() + input.leaseMs).toISOString();
	const renewed = await db
		.update(agentSessionRequests)
		.set({
			claimExpiresAt: expires,
			updatedAt: input.now.toISOString(),
		})
		.where(
			and(
				eq(agentSessionRequests.id, input.requestId),
				eq(agentSessionRequests.status, "claimed"),
				eq(agentSessionRequests.claimToken, input.claimToken),
				gt(agentSessionRequests.claimExpiresAt, input.now.toISOString()),
			),
		)
		.returning({ id: agentSessionRequests.id });
	return renewed.length === 1;
}
async function admitClaimedRequestInternal(
	db: RunnerDb,
	requestId: string,
	sessionId: string,
	claimToken: string,
	now: Date = new Date(),
) {
	const predicate = and(
		eq(agentSessionRequests.id, requestId),
		eq(agentSessionRequests.status, "claimed"),
		eq(agentSessionRequests.claimToken, claimToken),
		gt(agentSessionRequests.claimExpiresAt, now.toISOString()),
	);
	const updated = await db
		.update(agentSessionRequests)
		.set({
			status: "running",
			sessionId,
			claimedBy: null,
			claimedAt: null,
			claimToken: null,
			claimExpiresAt: null,
			updatedAt: nowIso(),
		})
		.where(predicate)
		.returning({ id: agentSessionRequests.id });
	if (updated.length !== 1) throw new Error(`Lost request custody before admission: ${requestId}`);
}
async function requeueClaimedRequestInternal(db: RunnerDb, requestId: string, claimToken: string) {
	const released = await db
		.update(agentSessionRequests)
		.set({
			status: "pending",
			claimedBy: null,
			claimedAt: null,
			claimToken: null,
			claimExpiresAt: null,
			updatedAt: nowIso(),
		})
		.where(
			and(
				eq(agentSessionRequests.id, requestId),
				eq(agentSessionRequests.status, "claimed"),
				eq(agentSessionRequests.claimToken, claimToken),
			),
		)
		.returning({ id: agentSessionRequests.id });
	return released.length === 1;
}
async function finishRequestInTxInternal(tx: RunnerWriteExecutor, input: TerminalInput) {
	const now = nowIso();
	const baseSet = {
		status: input.state,
		errorCode: input.failureCode ?? null,
		errorMessage: input.errorMessage ?? null,
		claimToken: null,
		claimExpiresAt: null,
		claimedBy: null,
		claimedAt: null,
		updatedAt: now,
	};
	const predicate =
		input.precondition === "running"
			? and(
					eq(agentSessionRequests.id, input.requestId),
					eq(agentSessionRequests.status, "running"),
					eq(agentSessionRequests.sessionId, input.sessionId),
					input.requireNoTerminationReason
						? sql`${agentSessionRequests.terminationReason} is null`
						: sql`true`,
				)
			: and(
					eq(agentSessionRequests.id, input.requestId),
					eq(agentSessionRequests.status, "claimed"),
					eq(agentSessionRequests.claimToken, input.claimToken),
				);
	const [winner] = await tx
		.update(agentSessionRequests)
		.set(input.precondition === "running" ? { ...baseSet, sessionId: input.sessionId } : baseSet)
		.where(predicate)
		.returning();
	if (!winner) return null;
	return winner;
}
function finishRequestInternal(db: RunnerDb, input: TerminalInput) {
	return db.transaction((tx: RunnerWriteExecutor) => finishRequestInTxInternal(tx, input));
}
async function findTerminationInternal(tx: RunnerWriteExecutor, requestId: string) {
	const [current] = await tx
		.select({ terminationReason: agentSessionRequests.terminationReason })
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, requestId))
		.limit(1);
	return current?.terminationReason;
}
async function requestTerminationInternal(
	db: RunnerDb,
	input: { readonly requestId: string; readonly reason: string; readonly requestedBy?: string },
) {
	const [request] = await db
		.select()
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, input.requestId))
		.limit(1);
	if (!request) throw new Error(`Unknown agent request ${input.requestId}`);
	if (["completed", "failed", "cancelled"].includes(request.status)) return "terminal";
	if (request.terminationReason === input.reason) return "idempotent";
	if (request.terminationReason) return "conflict";
	const now = /* @__PURE__ */ new Date().toISOString();
	const updated = await db
		.update(agentSessionRequests)
		.set({
			terminationReason: input.reason,
			terminationRequestedAt: now,
			terminationRequestedBy: input.requestedBy ?? null,
			updatedAt: now,
		})
		.where(
			and(
				eq(agentSessionRequests.id, input.requestId),
				eq(agentSessionRequests.status, "running"),
				sql`${agentSessionRequests.terminationReason} is null`,
			),
		)
		.returning({ id: agentSessionRequests.id });
	return updated.length === 1 ? "accepted" : "conflict";
}

/** Turn a baked resume into the session request that carries it. Resume takes the same provisioning path; sourceKind of its own so it's not mistaken for a new start. */
function queueResumeInternal(
	db: RunnerDb,
	reviewMessageId: string,
	resume: BakedSessionResumeRequest,
	idempotencyKey: string,
	context?: Pick<BakedRunRequest, "transcript" | "contextBundle" | "taskNotes" | "taskReferences">,
): Promise<AgentSessionRequest> {
	const teamId =
		context?.contextBundle?.kind === "task"
			? context.contextBundle.team.id
			: (resume.agentConfig?.teamId ?? undefined);
	const requestInput = agentSessionRequestInputSchema.parse({
		sourceKind: "review_resume",
		sourceId: reviewMessageId,
		streamId: `review_resume:${reviewMessageId}`,
		agentId: resume.agentId,
		...(teamId ? { teamId } : {}),
		taskId: resume.taskId ?? null,
		promptMode: "resume",
		idempotencyKey,
		sourceCorrelation: {
			reviewMessageId,
			threadId: resume.threadId,
			resumedSessionId: resume.sessionId,
		},
		// @lore: callingThreadId in resume — the thread the verdict came in; where the agent's answer belongs; absent → resumed agent's silence reaches nobody
		payloadJson: JSON.stringify({
			...(context?.transcript !== undefined ? { transcript: context.transcript } : {}),
			...(context?.contextBundle !== undefined ? { contextBundle: context.contextBundle } : {}),
			...(context?.taskNotes !== undefined ? { taskNotes: context.taskNotes } : {}),
			...(context?.taskReferences !== undefined ? { taskReferences: context.taskReferences } : {}),
			resume,
			callingThreadId: resume.threadId,
			...(resume.agentConfig ? { agentConfig: resume.agentConfig } : {}),
		}),
	});
	return insertRequestInternal(db, requestInput);
}

/** Queue a run the runner built from an inbox row; the same key twice is one request. */
function queueRunInternal(
	db: RunnerDb,
	baked: BakedRunRequest,
	idempotencyKey: string,
): Promise<AgentSessionRequest> {
	const requestInput = agentSessionRequestInputSchema.parse({
		sourceKind: baked.sourceKind,
		sourceId: baked.sourceId,
		streamId: baked.streamId,
		agentId: baked.defaultAgentId,
		teamId: baked.teamId,
		userId: baked.userId,
		taskId: baked.taskId,
		promptMode: PROMPT_MODE_BY_SOURCE[baked.sourceKind],
		idempotencyKey,
		sourceCorrelation: baked.sourceCorrelation,
		// baked transcript/contextBundle/agentConfig/callingThreadId/resume ride payloadJson onto the created AgentSessionRequest; model override is NOT baked (dispatch reads it live from agent_run_config)
		...(baked.transcript !== undefined ||
		baked.contextBundle !== undefined ||
		baked.taskNotes !== undefined ||
		baked.taskReferences !== undefined ||
		baked.agentConfig !== undefined ||
		baked.callingThreadId !== undefined ||
		baked.resume !== undefined ||
		baked.shareRepoOf !== undefined
			? {
					payloadJson: JSON.stringify({
						...(baked.transcript !== undefined ? { transcript: baked.transcript } : {}),
						...(baked.contextBundle !== undefined ? { contextBundle: baked.contextBundle } : {}),
						...(baked.taskNotes !== undefined ? { taskNotes: baked.taskNotes } : {}),
						...(baked.taskReferences !== undefined ? { taskReferences: baked.taskReferences } : {}),
						...(baked.agentConfig !== undefined ? { agentConfig: baked.agentConfig } : {}),
						// The session's calling thread id.
						...(baked.callingThreadId !== undefined
							? { callingThreadId: baked.callingThreadId }
							: {}),
						...(baked.resume !== undefined ? { resume: baked.resume } : {}),
						...(baked.shareRepoOf !== undefined ? { shareRepoOf: baked.shareRepoOf } : {}),
					}),
				}
			: {}),
	});
	return insertRequestInternal(db, requestInput);
}
function queryRequestInternal(exec: RunnerDb, query: FindQuery) {
	switch (query.by) {
		case "id":
			return findRequestIdInternal(exec, query.requestId);
		case "sessionId":
			return findRequestSessionInternal(exec, query.sessionId);
		case "terminationReason":
			return findTerminationInternal(exec, query.requestId);
		case "claimActive":
			return hasActiveRequestClaimInternal(exec, {
				requestId: query.requestId,
				claimToken: query.claimToken,
				now: query.now,
			});
	}
}
function mutateRequestInternal(
	db: RunnerDb,
	spec: TransitionSpec,
	options: { readonly now?: Date; readonly existingTransaction?: boolean } = {},
) {
	if (spec.to === "running") {
		return admitClaimedRequestInternal(
			db,
			spec.requestId,
			spec.sessionId,
			spec.claimToken,
			options.now,
		);
	}
	if (spec.to === "termination-requested") {
		return requestTerminationInternal(db, {
			requestId: spec.requestId,
			reason: spec.reason,
			requestedBy: spec.requestedBy,
		});
	}
	const terminalInput: TerminalInput =
		spec.precondition === "running"
			? {
					requestId: spec.requestId,
					precondition: "running",
					sessionId: spec.sessionId,
					state: spec.to,
					failureCode: spec.failureCode,
					errorMessage: spec.errorMessage,
					requireNoTerminationReason: spec.requireNoTerminationReason,
				}
			: {
					requestId: spec.requestId,
					precondition: "claimed",
					claimToken: spec.claimToken,
					state: spec.to,
					failureCode: spec.failureCode,
					errorMessage: spec.errorMessage,
				};
	return options.existingTransaction
		? finishRequestInTxInternal(db, terminalInput)
		: finishRequestInternal(db, terminalInput);
}
const PROMPT_MODE_BY_SOURCE: Record<string, string> = {
	task: "task",
	assistant: "conversation",
	knowledge: "knowledge",
};

/** Whose repo copies a helper's turn mounts: the task's owner, on that task. */
export interface ShareRepoOf {
	readonly taskId: string;
	readonly agentId: string;
}

/** A run the runner built from an inbox row: who runs, what it is about, and what the session reads. */
export type BakedRunRequest = {
	readonly defaultAgentId: string;
	readonly sourceKind: AgentSessionSourceKind;
	readonly sourceId: string;
	readonly streamId: string;
	readonly taskId?: string | null;
	readonly teamId?: string;
	readonly userId?: string;
	readonly sourceCorrelation: AgentSessionSourceCorrelation;
	/** A thread turn's transcript, oldest first. Absent for task and knowledge runs, which carry a `contextBundle`. */
	readonly transcript?: ReadonlyArray<{
		readonly senderId: string;
		/** The author's display name, so the agent can tell who said what. */
		readonly senderName?: string;
		/** Whether the author is an AI agent (true) or a person (false). */
		readonly senderIsAgent?: boolean;
		readonly payload: string;
		readonly type: string;
	}>;
	readonly contextBundle?: BakedContextBundle;
	/** Task-level notes from the task record, kept separate from session handover notes. */
	readonly taskNotes?: string;
	/** Explicit entity references attached to the task (source document, attachments, dependencies, review). */
	readonly taskReferences?: readonly string[];
	readonly agentConfig?: BakedAgentRunnableConfig;
	/** The thread the session answers in. Absent for task-free runs. */
	readonly callingThreadId?: string;
	/** When set, the provisioner resumes a finished session instead of starting fresh. */
	readonly resume?: BakedSessionResumeRequest;
	/** A turn in another agent's task thread: mount that agent's repo copies for the task instead of fresh worktrees, so both work in the same files. */
	readonly shareRepoOf?: ShareRepoOf;
};
export type FindQuery =
	| { readonly by: "id"; readonly requestId: string }
	| { readonly by: "sessionId"; readonly sessionId: string }
	| {
			readonly by: "claimActive";
			readonly requestId: string;
			readonly claimToken: string;
			readonly now: Date;
	  }
	| { readonly by: "terminationReason"; readonly requestId: string };
type TransitionSpec =
	| {
			readonly requestId: string;
			readonly to: "running";
			readonly sessionId: string;
			readonly claimToken: string;
	  }
	| {
			readonly requestId: string;
			readonly to: "termination-requested";
			readonly reason: string;
			readonly requestedBy?: string;
	  }
	| {
			readonly requestId: string;
			readonly to: "completed" | "failed" | "cancelled";
			readonly precondition: "running";
			readonly sessionId: string;
			readonly failureCode?: string;
			readonly errorMessage?: string;
			readonly requireNoTerminationReason?: boolean;
	  }
	| {
			readonly requestId: string;
			readonly to: "failed";
			readonly precondition: "claimed";
			readonly claimToken: string;
			readonly failureCode?: string;
			readonly errorMessage?: string;
	  };
export type SessionRequestTransition = TransitionSpec & {
	readonly transaction?: "existing";
};
export interface ClaimOptions {
	readonly workerId: string;
	readonly now: Date;
	readonly leaseMs: number;
}

export function queueRun(db: RunnerDb, baked: BakedRunRequest, idempotencyKey: string) {
	return queueRunInternal(db, baked, idempotencyKey);
}

/**
 * Re-queue a failed request for a later retry attempt.
 *
 * Inserts a new pending row that inherits all source/agent/payload fields from the
 * original but carries `attemptCount + 1` and a `retryAfter` timestamp so the claim
 * loop skips it until the backoff window elapses.
 */
export function requeueRun(
	db: RunnerDb,
	original: AgentSessionRequest,
	options: { readonly backoffMs: number; readonly previousError?: string },
): Promise<AgentSessionRequest> {
	const ts = nowIso();
	const retryAfter = new Date(Date.now() + options.backoffMs).toISOString();
	const nextAttempt = original.attemptCount + 1;
	const id = randomUUID();
	const idempotencyKey = `${original.idempotencyKey}:retry:${nextAttempt}`;
	const values = {
		id,
		sourceKind: original.sourceKind,
		sourceId: original.sourceId,
		streamId: original.streamId,
		taskId: original.taskId,
		agentId: original.agentId,
		teamId: original.teamId,
		userId: original.userId,
		promptMode: original.promptMode,
		payloadJson: original.payloadJson,
		sourceCorrelationJson: original.sourceCorrelationJson,
		idempotencyKey,
		status: "pending",
		attemptCount: nextAttempt,
		retryAfter,
		// Store the previous run's error so the next attempt can detect same-error-twice.
		previousError: options.previousError ?? null,
		// @lore: serverSessionId carry — first attempt's runner session UUID so later attempts report to the same server session.
		serverSessionId: original.serverSessionId ?? original.sessionId,
		createdAt: ts,
		updatedAt: ts,
	};
	return insertIdempotentRequest(db, values, "requeueRun: conflict insert produced no row");
}
/** Keep queued review resumes tied to the relocated session's working directory. */
export async function moveResumeSandboxPath(
	tx: RunnerWriteExecutor,
	agentId: string,
	sessionId: string,
	sandboxPath: string,
): Promise<void> {
	await tx
		.update(agentSessionRequests)
		.set({
			payloadJson: sql`jsonb_set(${agentSessionRequests.payloadJson}::jsonb, '{resume,sandboxPath}', to_jsonb(${sandboxPath}::text))::text`,
		})
		.where(
			and(
				eq(agentSessionRequests.agentId, agentId),
				eq(agentSessionRequests.sourceKind, "review_resume"),
				sql`${agentSessionRequests.payloadJson}::jsonb -> 'resume' ->> 'sessionId' = ${sessionId}`,
			),
		);
}

export function queueResume(
	db: RunnerDb,
	input: {
		readonly reviewMessageId: string;
		readonly resume: BakedSessionResumeRequest;
		readonly idempotencyKey: string;
	} & Pick<BakedRunRequest, "transcript" | "contextBundle" | "taskNotes" | "taskReferences">,
) {
	return queueResumeInternal(db, input.reviewMessageId, input.resume, input.idempotencyKey, {
		transcript: input.transcript,
		contextBundle: input.contextBundle,
		taskNotes: input.taskNotes,
		taskReferences: input.taskReferences,
	});
}
export function findSessionRequest(
	exec: RunnerDb,
	query: Extract<FindQuery, { by: "id" }>,
): Promise<AgentSessionRequest | undefined>;
export function findSessionRequest(
	exec: RunnerDb,
	query: Extract<FindQuery, { by: "sessionId" }>,
): Promise<Pick<AgentSessionRequest, "id"> | undefined>;
export function findSessionRequest(
	exec: RunnerDb,
	query: Extract<FindQuery, { by: "terminationReason" }>,
): Promise<string | null | undefined>;
export function findSessionRequest(
	exec: RunnerDb,
	query: Extract<FindQuery, { by: "claimActive" }>,
): Promise<boolean>;
export function findSessionRequest(exec: RunnerDb, query: FindQuery) {
	return queryRequestInternal(exec, query);
}
export function listSessionRequests(
	exec: RunnerDb,
	filter:
		| { readonly source: { readonly kind: AgentSessionSourceKind; readonly id: string } }
		| { readonly status: "running" },
): Promise<AgentSessionRequest[]> {
	return "source" in filter
		? listRequestsSourceInternal(exec, filter.source.kind, filter.source.id)
		: listRunningRequestsInternal(exec);
}
export function claimSessionRequest(
	exec: RunnerDb,
	selector:
		| {
				readonly next: true;
				readonly skipAgentIds?: readonly string[];
				readonly skipRequestIds?: readonly string[];
		  }
		| { readonly id: string },
	options: ClaimOptions,
) {
	const claim = { now: options.now, leaseMs: options.leaseMs };
	return "id" in selector
		? claimRequestIdInternal(exec, selector.id, options.workerId, claim)
		: claimNextRequestInternal(exec, options.workerId, selector, claim);
}
export function renewClaim(
	exec: RunnerDb,
	requestId: string,
	claimToken: string,
	options: Pick<ClaimOptions, "now" | "leaseMs">,
) {
	return extendRequestClaimInternal(exec, { requestId, claimToken, ...options });
}
export function releaseClaim(exec: RunnerDb, requestId: string, claimToken: string) {
	return requeueClaimedRequestInternal(exec, requestId, claimToken);
}
export function transitionSessionRequest(
	exec: RunnerWriteExecutor,
	transition: SessionRequestTransition & { readonly transaction: "existing" },
	options?: { readonly now?: Date },
): ReturnType<typeof mutateRequestInternal>;
export function transitionSessionRequest(
	exec: RunnerDb,
	transition: SessionRequestTransition,
	options?: { readonly now?: Date },
): ReturnType<typeof mutateRequestInternal>;
export function transitionSessionRequest(
	exec: RunnerDb | RunnerWriteExecutor,
	transition: SessionRequestTransition,
	options?: { readonly now?: Date },
) {
	const { transaction, ...spec } = transition;
	return mutateRequestInternal(exec, spec, {
		...options,
		existingTransaction: transaction === "existing",
	});
}

import type {
	AgentSessionSourceKind,
	ModelTier,
	SessionLifecycleCorrelation,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import { type AgentSessionRequest, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { and, eq } from "drizzle-orm";
import type { createProvisioner } from "./provisioner.js";

interface IngestionHandle {
	dispose(): void;
}
type SessionLifecyclePorts = Parameters<typeof createProvisioner>[0];
/** `TransitionPorts` carries only the own-state `sessionRequests` port the "request" disposition path needs. */
type TransitionPorts = Pick<SessionLifecyclePorts, "sessionRequests">;

/** `cost_cap` is absent — the cap gate does not exist. */
const TERMINATION_REASONS = ["user_done", "user_crashed", "handoff", "shutdown"] as const;
type AgentTerminationReason = (typeof TERMINATION_REASONS)[number];

const TERMINATION_DISPOSITIONS = {
	user_done: { state: "cancelled", failureCode: null },
	user_crashed: { state: "failed", failureCode: null },
	handoff: { state: "completed", failureCode: null },
	shutdown: { state: "failed", failureCode: "RUNTIME_LOST" },
} as const;

function requestAgentTermination(
	db: RunnerDb,
	input: { requestId: string; reason: AgentTerminationReason; requestedBy?: string },
	ports: TransitionPorts,
): Promise<"accepted" | "idempotent" | "conflict" | "terminal"> {
	return ports.sessionRequests.transitionSessionRequest(db, {
		to: "termination-requested",
		requestId: input.requestId,
		reason: input.reason,
		requestedBy: input.requestedBy,
	}) as Promise<"accepted" | "idempotent" | "conflict" | "terminal">;
}

async function transitionAgentRunLifecycle(
	db: RunnerDb,
	eventBus: EventBus,
	input: {
		readonly requestId: string;
		readonly state: "completed" | "failed" | "cancelled";
		readonly sessionId?: string;
		readonly claimToken?: string;
		readonly failureCode?: string;
		readonly errorMessage?: string;
	},
	ports: TransitionPorts,
): Promise<void> {
	const row = await db.transaction(async (tx) => {
		const txDb = tx as RunnerDb;
		const current = await ports.sessionRequests.findSessionRequest(txDb, {
			by: "terminationReason",
			requestId: input.requestId,
		});
		if (current === undefined) return null;
		const reason = current as AgentTerminationReason | null;
		const disposition = reason ? TERMINATION_DISPOSITIONS[reason] : null;
		const effectiveState = disposition?.state ?? input.state;
		const effectiveFailureCode = disposition
			? (disposition.failureCode ?? undefined)
			: input.failureCode;
		if (input.sessionId) {
			return ports.sessionRequests.transitionSessionRequest(txDb, {
				requestId: input.requestId,
				precondition: "running",
				sessionId: input.sessionId,
				to: effectiveState,
				failureCode: effectiveFailureCode,
				errorMessage: input.errorMessage,
				requireNoTerminationReason: !reason && effectiveState === "completed",
				transaction: "existing",
			}) as Promise<AgentSessionRequest | null>;
		}
		if (!input.claimToken) {
			throw new Error(
				`transitionAgentRunLifecycle requires sessionId or claimToken for ${input.requestId}`,
			);
		}
		return ports.sessionRequests.transitionSessionRequest(txDb, {
			requestId: input.requestId,
			precondition: "claimed",
			claimToken: input.claimToken,
			to: "failed",
			failureCode: effectiveFailureCode,
			errorMessage: input.errorMessage,
			transaction: "existing",
		}) as Promise<AgentSessionRequest | null>;
	});
	if (!row) throw new Error(`Unknown agent request ${input.requestId}`);
	// @lore: persistence precedes publication — domain projections can always reload the terminal truth; execution callbacks never cross into core domains
	eventBus.emit({
		type: "agent_run_lifecycle_changed",
		streamId: row.streamId,
		requestId: row.id,
		sourceKind: row.sourceKind as AgentSessionSourceKind,
		sourceId: row.sourceId,
		state: row.status as "completed" | "failed" | "cancelled",
		sessionId: row.sessionId ?? undefined,
		// Read back off the row the CAS just wrote, not off `input` — the row is
		// the durable truth, and a termination reason may have overridden the
		// caller's own code (see `TERMINATION_DISPOSITIONS` above).
		failureCode: row.errorCode ?? undefined,
		errorMessage: row.errorMessage ?? undefined,
		timestamp: Date.now(),
	});
}

async function recoverRequestedTerminations(
	db: RunnerDb,
	eventBus: EventBus,
	ports: TransitionPorts,
): Promise<number> {
	const requests = await ports.sessionRequests.listSessionRequests(db, { status: "running" });
	let recovered = 0;
	for (const request of requests) {
		const reason = await ports.sessionRequests.findSessionRequest(db, {
			by: "terminationReason",
			requestId: request.id,
		});
		if (!(reason && request.sessionId)) continue;
		const disposition = TERMINATION_DISPOSITIONS[reason as AgentTerminationReason];
		await transitionAgentRunLifecycle(
			db,
			eventBus,
			{
				requestId: request.id,
				state: disposition.state,
				sessionId: request.sessionId,
				failureCode: disposition.failureCode ?? undefined,
			},
			ports,
		);
		recovered += 1;
	}
	return recovered;
}

interface SessionContext {
	sessionId: string;
	agentId: string;
	taskId: string | null;
	sandboxPath: string;
	ingestion: IngestionHandle;
	/** Correlates every observability event for this session. */
	traceId: string;
	readonly requestContext?: SessionLifecycleCorrelation;
	/** Harness type (adapter meta.type) that actually ran this session. Used to key scope pauses. */
	readonly harnessType?: string;
}
async function endSession(
	db: RunnerDb,
	eventBus: EventBus,
	context: SessionContext,
	terminalOutcome: "completed" | "not_returned" | "stopped" = "completed",
	tokensByTier?: Partial<Record<ModelTier, { prompt: number; completion: number }>>,
): Promise<void> {
	context.ingestion.dispose();

	await writeTerminalSession(db, eventBus, context, terminalOutcome, tokensByTier);
}

function crashSession(
	db: RunnerDb,
	eventBus: EventBus,
	context: SessionContext,
	tokensByTier?: Partial<Record<ModelTier, { prompt: number; completion: number }>>,
	errorMessage?: string,
): Promise<boolean> {
	try {
		context.ingestion.dispose();
	} catch {
		// Crash teardown may leave ingestion in a bad state.
	}
	return writeTerminalSession(db, eventBus, context, "crashed", tokensByTier, errorMessage);
}

async function writeTerminalSession(
	db: RunnerDb,
	eventBus: EventBus,
	context: SessionContext,
	terminalOutcome: "completed" | "not_returned" | "stopped" | "crashed",
	tokensByTier?: Partial<Record<ModelTier, { prompt: number; completion: number }>>,
	errorMessage?: string,
): Promise<boolean> {
	const now = new Date().toISOString();
	// @lore: stopped session — state is "stopped" not "done"; terminalOutcome:"stopped" keeps lifecycle-propagation.ts (acts only on outcome==="completed") inert
	const state =
		terminalOutcome === "stopped" || terminalOutcome === "crashed" ? terminalOutcome : "done";
	const updated = await db
		.update(sessions)
		.set({ state, outcome: terminalOutcome, endedAt: now })
		.where(and(eq(sessions.id, context.sessionId), eq(sessions.state, "active")))
		.returning({ id: sessions.id });

	// Gate emit on rowCount, not merely on "the UPDATE ran" — a handoff-ended session (already 'done') whose detached tail calls endSession must not emit a spurious session_ended.
	if (updated.length > 0) {
		eventBus.emit({
			type: "session_ended",
			streamId: context.sessionId,
			sessionId: context.sessionId,
			agentId: context.agentId,
			taskId: context.taskId,
			...(context.requestContext
				? {
						requestId: context.requestContext.requestId,
						sourceKind: context.requestContext.sourceKind,
						sourceId: context.requestContext.sourceId,
						sourceCorrelation: context.requestContext.sourceCorrelation,
					}
				: {}),
			timestamp: Date.now(),
			outcome: terminalOutcome,
			...(context.harnessType ? { harnessType: context.harnessType } : {}),
			...(errorMessage ? { errorMessage } : {}),
			...(tokensByTier && Object.keys(tokensByTier).length > 0 ? { tokensByTier } : {}),
		});
	}
	return updated.length > 0;
}

/** Single public transition operation for durable requests and admitted sessions. */
export function transitionRun(
	deps: {
		readonly db: RunnerDb;
		readonly eventBus: EventBus;
		readonly ports: TransitionPorts;
	},
	spec:
		| { readonly target: "request"; readonly intent: "recover-terminations" }
		| {
				readonly target: "request";
				readonly requestId: string;
				readonly intent: "request-termination";
				readonly reason: AgentTerminationReason;
				readonly requestedBy?: string;
		  }
		| {
				readonly target: "request";
				readonly requestId: string;
				readonly intent: "terminalize";
				readonly state: "completed" | "failed" | "cancelled";
				readonly sessionId?: string;
				readonly claimToken?: string;
				readonly failureCode?: string;
				readonly errorMessage?: string;
		  }
		| {
				readonly target: "session";
				readonly context: SessionContext;
				readonly disposition: "end" | "crash";
				readonly terminalOutcome?: "completed" | "not_returned" | "stopped";
				/**
				 * The session's
				 * accumulated per-tier token counts, carried through onto the
				 * `session_ended` emit's additive `tokensByTier` field — see
				 * `endSession`/`crashSession`'s own comment.
				 */
				readonly tokensByTier?: Partial<Record<ModelTier, { prompt: number; completion: number }>>;
				/** First harness error message captured before the crash. Forwarded onto `session_ended` so retry subscribers classify without an extra DB read. */
				readonly errorMessage?: string;
		  },
): Promise<unknown> {
	if (spec.target === "request") {
		if (spec.intent === "recover-terminations") {
			return recoverRequestedTerminations(deps.db, deps.eventBus, deps.ports);
		}
		return spec.intent === "request-termination"
			? requestAgentTermination(deps.db, spec, deps.ports)
			: transitionAgentRunLifecycle(deps.db, deps.eventBus, spec, deps.ports);
	}
	return spec.disposition === "end"
		? endSession(deps.db, deps.eventBus, spec.context, spec.terminalOutcome, spec.tokensByTier)
		: crashSession(deps.db, deps.eventBus, spec.context, spec.tokensByTier, spec.errorMessage);
}

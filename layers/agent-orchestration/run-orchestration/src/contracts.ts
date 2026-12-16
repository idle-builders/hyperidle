import type {
	AgentSessionSourceCorrelation,
	AgentSessionSourceKind,
	BakedAgentRunnableConfig,
	BakedContextBundle,
	BakedSessionResumeRequest,
	ModelTier,
	ServerSessionOutcome,
	SessionOutcome,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import type { ConversationMessage, SessionMetrics } from "@hyperidle/harness-protocol";
import type { AgentSessionRequest, RunnerDb } from "@hyperidle/runner-db";

/** Payload a session-lifecycle reporter sends to the server for one state transition. */
export interface SessionReportInput {
	readonly agentId: string;
	readonly sessionId: string;
	readonly taskId: string | null;
	readonly threadId?: string | null;
	readonly state: "queued" | "running" | "ended";
	readonly outcome?: ServerSessionOutcome;
	readonly handoverNotes?: string | null;
	readonly failureReason?: string | null;
	readonly tokensJson?: string | null;
	readonly attempt?: number;
}

/** Optional port: report session lifecycle to the server. Absent → no server-side session record. */
export interface SessionReporter {
	report(input: SessionReportInput): Promise<void>;
}

/** Deps `HarnessPort`'s two methods need. `TDb` is the composition root's real DB type. */
export interface HarnessPortDeps<TDb = unknown> {
	readonly db: TDb;
	readonly eventBus: EventBus;
	readonly onHarnessStarted?: () => void;
}

/**
 * Narrow mirror of `@hyperidle/session-lifecycle`'s `ProvisionSessionParams`
 * — every field `run-orchestration` constructs when dispatching a run.
 */
export interface RunContextBundle {
	readonly taskId: string | null;
	readonly agentId: string;
	readonly productId: string;
	readonly modelTier?: ModelTier;
	readonly requestContext?: {
		readonly requestId: string;
		readonly sourceKind: AgentSessionSourceKind;
		readonly sourceId: string;
		readonly sourceCorrelation: AgentSessionSourceCorrelation;
	};
	/** Opaque pass-through — `session-lifecycle`-owned `RegistrySessionWorkflow`. Never inspected here. */
	readonly sessionWorkflow?: unknown;
	readonly contextBundle?: BakedContextBundle;
	readonly agentConfig?: BakedAgentRunnableConfig;
	readonly callingThreadId?: string;
	readonly transcript?: readonly ConversationMessage[];
	readonly resume?: BakedSessionResumeRequest;
	/** For a collaborator run (sourceKind=assistant with taskId): the task owner's agentId, so Phase 4.5 mounts their working copy. */
	readonly ownerAgentId?: string;
}

/** Narrow mirror of `@hyperidle/session-lifecycle`'s `AdmittedSession`. */
export interface AdmittedRun {
	readonly sessionId: string;
	readonly sessionContext: { readonly taskId: string | null };
	readonly releaseSlot?: () => void;
}

/** Full mirror of `@hyperidle/session-lifecycle`'s `ProvisionSessionResult`. */
export interface HarnessRunOutput {
	readonly sessionId: string;
	readonly outcome: SessionOutcome;
	readonly taskId: string | null;
	readonly returnVerdict?: "returned" | "not_returned";
	readonly forceReturnCount: number;
	readonly metrics?: SessionMetrics;
	/** First error-event message from the harness stream when outcome is "crashed". */
	readonly errorMessage?: string;
}

/** Application-injected port for "dispatch a run to some execution". */
export interface HarnessPort<TDb = unknown> {
	admitSession(deps: HarnessPortDeps<TDb>, bundle: RunContextBundle): Promise<AdmittedRun>;
	runSession(
		deps: HarnessPortDeps<TDb>,
		bundle: RunContextBundle,
		admitted: AdmittedRun,
		onHarnessStarted?: () => void,
	): Promise<HarnessRunOutput>;
}

type RunOrchestrationTerminationReason = "user_done" | "user_crashed" | "handoff" | "shutdown";

interface RunOrchestrationSessionContext {
	readonly taskId: string | null;
}

interface RunOrchestrationSessionLifecycleRuntime {
	requestAgentTermination(
		db: RunnerDb,
		input: {
			requestId: string;
			reason: RunOrchestrationTerminationReason;
			requestedBy?: string;
		},
	): Promise<"accepted" | "idempotent" | "conflict" | "terminal">;
	recoverRequestedTerminations(db: RunnerDb, eventBus: EventBus): Promise<number>;
	transitionAgentRunLifecycle(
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
	): Promise<void>;
	crashSession(
		db: RunnerDb,
		eventBus: EventBus,
		context: RunOrchestrationSessionContext,
		errorMessage?: string,
	): Promise<boolean>;
}

type RunOrchestrationSessionProvisioner = HarnessPort<RunnerDb>;

// ---------------------------------------------------------------------------
// Aggregate deps bundle (per registration entry point)
// ---------------------------------------------------------------------------

export interface RuntimePorts {
	readonly sessionRequests: {
		claimSessionRequest(
			exec: RunnerDb,
			selector:
				| { next: true; skipAgentIds?: readonly string[]; skipRequestIds?: readonly string[] }
				| { id: string },
			options: { workerId: string; now: Date; leaseMs: number },
		): Promise<AgentSessionRequest | null>;
		findSessionRequest(
			exec: RunnerDb,
			query: { by: "id"; requestId: string },
		): Promise<AgentSessionRequest | undefined>;
		findSessionRequest(
			exec: RunnerDb,
			query: { by: "sessionId"; sessionId: string },
		): Promise<Pick<AgentSessionRequest, "id"> | undefined>;
		findSessionRequest(
			exec: RunnerDb,
			query: { by: "claimActive"; requestId: string; claimToken: string; now: Date },
		): Promise<boolean>;
		listSessionRequests(
			exec: RunnerDb,
			filter: { source: { kind: AgentSessionSourceKind; id: string } } | { status: "running" },
		): Promise<AgentSessionRequest[]>;
		releaseClaim(exec: RunnerDb, requestId: string, claimToken: string): Promise<boolean>;
		renewClaim(
			exec: RunnerDb,
			requestId: string,
			claimToken: string,
			options: { now: Date; leaseMs: number },
		): Promise<boolean>;
		transitionSessionRequest(
			exec: RunnerDb,
			transition:
				| { requestId: string; to: "running"; sessionId: string; claimToken: string }
				| {
						requestId: string;
						to: "completed" | "failed" | "cancelled";
						precondition: "running";
						sessionId: string;
						failureCode?: string;
						errorMessage?: string;
						requireNoTerminationReason?: boolean;
				  }
				| {
						requestId: string;
						to: "failed";
						precondition: "claimed";
						claimToken: string;
						failureCode?: string;
						errorMessage?: string;
				  },
			options?: { now?: Date },
		): Promise<
			| AgentSessionRequest
			| null
			| boolean
			// biome-ignore lint/suspicious/noConfusingVoidType: matches another overload of this port that returns Promise<void>; replacing with `undefined` breaks overload-signature compatibility.
			| void
			| "accepted"
			| "idempotent"
			| "conflict"
			| "terminal"
		>;
		abortSessionRun(sessionId: string, reason: "stop" | "return"): Promise<boolean>;
		requeueRun(
			exec: RunnerDb,
			original: AgentSessionRequest,
			options: { backoffMs: number; previousError?: string },
		): Promise<AgentSessionRequest>;
	};
	readonly sessionLifecycle: RunOrchestrationSessionLifecycleRuntime;
	/** Test-only execution seam; production runSession binds the internal provisioner. */
	readonly sessionProvisioner?: RunOrchestrationSessionProvisioner;
	/** Optional: forward session lifecycle events to the server. Absent → no server-side mirror. */
	readonly sessionReporter?: SessionReporter;
	/** Optional: send a desktop notice when an agent's account has trouble (signed out, quota, etc.). */
	readonly agentNotify?: {
		accountTrouble(agentId: string, reason: string): void;
	};
}

export type RunResult =
	| {
			readonly mode: "assembled";
			readonly context: Awaited<
				ReturnType<
					ReturnType<typeof import("./context.js").createContextAssembler>["assembleAgentContext"]
				>
			>;
	  }
	| { readonly mode: "admitted"; readonly sessionId: string }
	| ({ readonly mode: "completed" } & HarnessRunOutput);
export type RunOptions =
	| {
			readonly mode: "durable";
			readonly request: AgentSessionRequest;
			readonly completion?: "admit" | "await";
			readonly input?: never;
			readonly workerId?: string;
			readonly claim?: { readonly now: Date; readonly leaseMs: number };
			readonly modelTier?: RunContextBundle["modelTier"];
			readonly sessionWorkflow?: RunContextBundle["sessionWorkflow"];
	  }
	| {
			readonly mode: "one-shot";
			readonly completion: "admit" | "await";
			readonly input: RunContextBundle;
	  }
	| {
			readonly mode: "assemble";
			readonly input: Parameters<
				ReturnType<typeof import("./context.js").createContextAssembler>["assembleAgentContext"]
			>[0];
	  };

export type RunTransitionSpec = Parameters<typeof import("./transition-run.js").transitionRun>[1];
export interface RuntimeDeps {
	readonly db: RunnerDb;
	readonly eventBus?: EventBus;
	readonly runtime?: Parameters<
		ReturnType<typeof import("./provisioner.js").createProvisioner>["admit"]
	>[0];
	/**
	 * An optional per-agent model override
	 * (baked onto every kind's `agentConfig.modelId`/`modelProvider`, uniform,
	 * not assistant-only). Absent means "no override, tier only".
	 */
	readonly ports?: RuntimePorts;
	readonly composition: {
		readonly context: Parameters<typeof import("./context.js").createContextAssembler>[0];
		readonly provisioner?: Omit<
			Parameters<typeof import("./provisioner.js").createProvisioner>[0],
			"contextAssembly"
		>;
		readonly writeback?: Omit<
			Parameters<
				ReturnType<typeof import("./writeback-processor.js").createWritebackProcessor>["subscribe"]
			>[0],
			"eventBus"
		>;
	};
}
export interface RuntimeHandle {
	dispose(): Promise<void>;
}

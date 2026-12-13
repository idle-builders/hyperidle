import { z } from "zod";
import { AGENT_SESSION_SOURCE_KINDS } from "../session-request.js";
import { MODEL_TIERS } from "../types.js";
import type { ActionDeclaration } from "./action.js";

// SESSION_STATES — derived from actual writers: "active" (create), "done"/"crashed" (transition-run.ts), "stopped" (request-run-stop-for-tasks.ts). "failed" belongs to agent_session_requests, not sessions.

export const SESSION_STATES = ["active", "done", "stopped", "crashed"] as const;
export type SessionState = (typeof SESSION_STATES)[number];

// state/outcome are plain nullable strings (free-text column); SESSION_STATES is the closed set a filter validates against, not a constraint on the row itself.

export const SessionRowSchema = z.object({
	id: z.string(),
	agentId: z.string(),
	taskId: z.string().nullable(),
	/** The conversation the session answered in, when a message there started it. */
	threadId: z.string().nullable(),
	startedAt: z.string(),
	endedAt: z.string().nullable(),
	state: z.string().nullable(),
	outcome: z.string().nullable(),
	notes: z.string().nullable(),
	/** `sessions.model_tier` is `NOT NULL`, and every writer sets it from the closed `ModelTier` type. */
	modelTier: z.enum(MODEL_TIERS),
	/** `sessions.source_kind` is nullable text, written from the closed `AgentSessionSourceKind` type when set. */
	sourceKind: z.enum(AGENT_SESSION_SOURCE_KINDS).nullable(),
});
export type SessionRow = z.infer<typeof SessionRowSchema>;

// --- Server-side session record (the server's mirror of a runner session) ---

export const SERVER_SESSION_STATES = ["queued", "running", "ended"] as const;
export type ServerSessionState = (typeof SERVER_SESSION_STATES)[number];

export const SERVER_SESSION_OUTCOMES = ["completed", "failed", "stopped", "paused"] as const;
export type ServerSessionOutcome = (typeof SERVER_SESSION_OUTCOMES)[number];

export const ServerSessionSchema = z.object({
	id: z.string(),
	agentId: z.string(),
	taskId: z.string().nullable(),
	threadId: z.string().nullable(),
	state: z.enum(SERVER_SESSION_STATES),
	outcome: z.enum(SERVER_SESSION_OUTCOMES).nullable(),
	attempt: z.number().int(),
	failureReason: z.string().nullable(),
	handoverNotes: z.string().nullable(),
	queuedAt: z.string().nullable(),
	startedAt: z.string().nullable(),
	endedAt: z.string().nullable(),
});
export type ServerSession = z.infer<typeof ServerSessionSchema>;

const EditSessionInputSchema = z
	.object({
		id: z.string(),
		reportId: z.uuid().optional(),
		taskId: z.string().nullable().optional(),
		threadId: z.string().nullable().optional(),
		state: z.enum(SERVER_SESSION_STATES),
		outcome: z.enum(SERVER_SESSION_OUTCOMES).nullable().optional(),
		attempt: z.number().int().min(1).optional(),
		failureReason: z.string().nullable().optional(),
		handoverNotes: z.string().nullable().optional(),
		/** Tokens consumed by this session, by tier — added to task.tokens_actual_json when present. */
		tokensJson: z.string().nullable().optional(),
	})
	.strict();
export type EditSessionInput = z.infer<typeof EditSessionInputSchema>;

const SearchSessionsInputSchema = z
	.object({
		taskId: z.string().optional(),
		threadId: z.string().optional(),
		agentId: z.string().optional(),
		state: z.enum(SERVER_SESSION_STATES).optional(),
		/** Only ended sessions with handover notes, ordered by most recent end. */
		withHandoverNotes: z.boolean().optional(),
		limit: z.number().int().min(1).max(100).optional(),
	})
	.strict();
export type SearchSessionsInput = z.infer<typeof SearchSessionsInputSchema>;

export const editSession: ActionDeclaration<EditSessionInput, ServerSession> = {
	name: "edit_session",
	sentence:
		"Create or update a session record. The calling agent may only manage its own sessions.",
	input: EditSessionInputSchema,
	output: ServerSessionSchema,
};

export const searchSessions: ActionDeclaration<SearchSessionsInput, ServerSession[]> = {
	name: "search_sessions",
	sentence: "Search session records. Filter by task, thread, agent or state. Returns newest first.",
	input: SearchSessionsInputSchema,
	output: z.array(ServerSessionSchema),
};

const StopSessionInputSchema = z
	.object({
		/** The session to stop. */
		id: z.string(),
	})
	.strict();
export type StopSessionInput = z.infer<typeof StopSessionInputSchema>;

export const stopSession: ActionDeclaration<StopSessionInput, null> = {
	name: "stop_session",
	sentence:
		"Request that a running session be stopped. The agent's runner acts on the request via its inbox. Only the agent's owner or a team member may stop it.",
	input: StopSessionInputSchema,
	output: z.null(),
};

export const SESSION_ACTIONS = {
	edit_session: editSession,
	search_sessions: searchSessions,
	stop_session: stopSession,
} as const;

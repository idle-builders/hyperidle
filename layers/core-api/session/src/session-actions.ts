/**
 * Session actions: edit_session, search_sessions, stop_session.
 *
 * edit_session: the calling agent (ctx.actor) creates or updates its own session.
 * search_sessions: everyone who can see the task or thread.
 * stop_session: the agent's owner or any team member requests the session be stopped.
 *
 * Reactions on edit_session:
 * - state → "running": transition task to in_progress (if legal), mark dispatch attempt running.
 * - state → "ended": mark dispatch attempt completed/failed/cancelled, add tokens to task.
 */

import type { HyperIdleDb, WriteExecutor } from "@hyperidle/db";
import type {
	ActionResult,
	EditSessionInput,
	SearchSessionsInput,
	ServerSession,
	StopSessionInput,
} from "@hyperidle/domain-model";
import {
	editSession,
	searchSessions as searchSessionsDeclaration,
	stopSession as stopSessionDeclaration,
} from "@hyperidle/domain-model";
import type { Action, ActionContext } from "./action-types.js";
import * as sessionDb from "./session-service.js";

/** Injected task-side operations — session may not import @hyperidle/task (service→service crossing). */
export interface SessionActionsDeps {
	visibleThreads(db: HyperIdleDb, actor: string, ids: string[]): Promise<ReadonlySet<string>>;
	readonly task: {
		/** Move task to in_progress only if currently in a legal from-state; no-ops otherwise. */
		transitionToInProgress(exec: WriteExecutor, taskId: string, now: string): Promise<void>;
		/** Merge tokens from a finished session into the task's tokens_actual_json. */
		mergeTokens(
			exec: WriteExecutor,
			taskId: string,
			tokensJson: string,
			now: string,
		): Promise<void>;
	};
	readonly attempt: {
		/** Mark the latest `requested` attempt for this task+agent → `running`. */
		markRunning(exec: WriteExecutor, taskId: string, agentId: string, now: string): Promise<void>;
		/** Mark the latest `running` attempt for this task+agent → completed/failed/cancelled. */
		markEnded(
			exec: WriteExecutor,
			taskId: string,
			agentId: string,
			status: "completed" | "failed" | "cancelled",
			now: string,
		): Promise<void>;
	};
	/** Injected agent ownership lookups — session may not import @hyperidle/user directly. */
	readonly agents: {
		/** ownerUserId and teamIds for the given agent, or undefined if not found. */
		findAgent(
			db: HyperIdleDb,
			id: string,
		): Promise<{ ownerUserId: string | null; teamIds: readonly string[] } | undefined>;
		/** All team ids the actor belongs to. */
		findActorTeamIds(db: HyperIdleDb, actorId: string): Promise<readonly string[]>;
	};
	/** Injected inbox insertion — session may not import @hyperidle/user directly. */
	readonly inbox: {
		/** Insert a stop row for the agent's inbox, idempotent on (userId, key). */
		insertStopRow(db: HyperIdleDb, agentId: string, sessionId: string): Promise<void>;
	};
	/** Push a WS nudge so subscribed pages re-fetch. Absent in test compositions that don't need WS pushes. */
	readonly notify?: {
		push(topic: string, envelope: unknown): void;
	};
}

export function createSessionActions(deps: SessionActionsDeps): readonly Action[] {
	async function editSessionRun(
		ctx: ActionContext,
		input: EditSessionInput,
	): Promise<ActionResult<ServerSession>> {
		const { session, applied } = await ctx.db.transaction(async (tx) => {
			const result = await sessionDb.upsertSession(tx, {
				id: input.id,
				agentId: ctx.actor,
				taskId: input.taskId ?? null,
				threadId: input.threadId ?? null,
				state: input.state,
				outcome: input.outcome ?? null,
				attempt: input.attempt,
				failureReason: input.failureReason ?? null,
				handoverNotes: input.handoverNotes ?? null,
				reportId: input.reportId,
			});

			if (!result.applied) return result;

			const taskId = input.taskId ?? null;

			if (input.state === "running" && result.session.state === "running" && taskId) {
				await deps.task.transitionToInProgress(tx, taskId, ctx.now);
				await deps.attempt.markRunning(tx, taskId, ctx.actor, ctx.now);
			}

			if (input.state === "ended" && taskId) {
				const outcome = input.outcome ?? "completed";
				const attemptStatus: "completed" | "failed" | "cancelled" =
					outcome === "completed" ? "completed" : outcome === "stopped" ? "cancelled" : "failed";
				await deps.attempt.markEnded(tx, taskId, ctx.actor, attemptStatus, ctx.now);
			}

			// Merge tokens on any state if provided — retried attempts report their usage
			// on queued so the task accumulates tokens across all attempts, not only the last.
			const tokensJson = input.tokensJson ?? null;
			if (taskId && tokensJson && tokensJson !== "null") {
				await deps.task.mergeTokens(tx, taskId, tokensJson, ctx.now);
			}

			return result;
		});

		if (session.agentId !== ctx.actor) {
			return {
				ok: false,
				problems: [{ code: "forbidden", message: "You may only manage your own sessions." }],
			};
		}
		if (!applied) return { ok: true, data: session };

		deps.notify?.push("sessions:running", {
			type: "update",
			topic: "sessions:running",
		});
		if (session.taskId) {
			deps.notify?.push(`task:${session.taskId}`, {
				type: "update",
				topic: `task:${session.taskId}`,
			});
		}
		if (session.threadId) {
			deps.notify?.push(`thread:${session.threadId}`, {
				type: "update",
				topic: `thread:${session.threadId}`,
			});
		}

		return { ok: true, data: session };
	}

	async function searchSessionsRun(
		ctx: ActionContext,
		input: SearchSessionsInput,
	): Promise<ActionResult<ServerSession[]>> {
		if (input.threadId !== undefined) {
			const visible = await deps.visibleThreads(ctx.db, ctx.actor, [input.threadId]);
			const data = visible.has(input.threadId) ? await sessionDb.searchSessions(ctx.db, input) : [];
			return { ok: true, data };
		}

		const limit = input.limit ?? 50;
		const batchSize = 50;
		const data: ServerSession[] = [];
		for (let offset = 0; data.length < limit; offset += batchSize) {
			const rows = await sessionDb.searchSessions(ctx.db, { ...input, limit: batchSize }, offset);
			const ids = [...new Set(rows.flatMap((row) => (row.threadId != null ? [row.threadId] : [])))];
			const visible =
				ids.length > 0 ? await deps.visibleThreads(ctx.db, ctx.actor, ids) : undefined;
			data.push(...rows.filter((row) => row.threadId == null || visible?.has(row.threadId)));
			if (rows.length < batchSize) break;
		}
		return { ok: true, data: data.slice(0, limit) };
	}

	async function stopSessionRun(
		ctx: ActionContext,
		input: StopSessionInput,
	): Promise<ActionResult<null>> {
		const session = await sessionDb.getSession(ctx.db, input.id);
		if (!session) {
			return {
				ok: false,
				problems: [{ code: "not_found", message: "Session not found." }],
			};
		}
		if (session.state === "ended") {
			// Already done — idempotent success.
			return { ok: true, data: null };
		}

		const agent = await deps.agents.findAgent(ctx.db, session.agentId);
		if (!agent) {
			return {
				ok: false,
				problems: [{ code: "not_found", message: "Agent not found." }],
			};
		}

		// Same people who may edit the agent: the owner, or any team member.
		const isOwner = agent.ownerUserId === ctx.actor;
		const isTeamMember =
			!isOwner &&
			agent.teamIds.length > 0 &&
			(await deps.agents.findActorTeamIds(ctx.db, ctx.actor)).some((t) =>
				agent.teamIds.includes(t),
			);

		if (!(isOwner || isTeamMember)) {
			return {
				ok: false,
				problems: [
					{
						code: "forbidden",
						message: "Only the agent's owner or a team member may stop it.",
					},
				],
			};
		}

		await deps.inbox.insertStopRow(ctx.db, session.agentId, input.id);
		return { ok: true, data: null };
	}

	return [
		{ declaration: editSession, run: editSessionRun } as Action,
		{ declaration: searchSessionsDeclaration, run: searchSessionsRun } as Action,
		{ declaration: stopSessionDeclaration, run: stopSessionRun } as Action,
	];
}

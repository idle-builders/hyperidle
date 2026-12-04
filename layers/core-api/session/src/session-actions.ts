/**
 * Session actions: edit_session and search_sessions.
 *
 * edit_session: the calling agent (ctx.actor) creates or updates its own session.
 * search_sessions: anyone who can see the task or thread.
 *
 * Reactions on edit_session:
 * - state → "running": transition task to in_progress (if legal), mark dispatch attempt running.
 * - state → "ended": mark dispatch attempt completed/failed/cancelled, add tokens to task.
 */

import type { WriteExecutor } from "@hyperidle/db";
import type {
	ActionResult,
	EditSessionInput,
	SearchSessionsInput,
	ServerSession,
} from "@hyperidle/domain-model";
import { editSession, searchSessions as searchSessionsDeclaration } from "@hyperidle/domain-model";
import type { Action, ActionContext } from "./action-types.js";
import * as sessionDb from "./session-service.js";

/** Injected task-side operations — session may not import @hyperidle/task (service→service crossing). */
export interface SessionActionsDeps {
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
}

export function createSessionActions(deps: SessionActionsDeps): readonly Action[] {
	async function editSessionRun(
		ctx: ActionContext,
		input: EditSessionInput,
	): Promise<ActionResult<ServerSession>> {
		// If the session already exists, only its owner may update it.
		const existing = await sessionDb.getSession(ctx.db, input.id);
		if (existing && existing.agentId !== ctx.actor) {
			return {
				ok: false,
				problems: [{ code: "forbidden", message: "You may only manage your own sessions." }],
			};
		}

		const session = await ctx.db.transaction(async (tx) => {
			const row = await sessionDb.upsertSession(tx, {
				id: input.id,
				agentId: ctx.actor,
				taskId: input.taskId ?? null,
				threadId: input.threadId ?? null,
				state: input.state,
				outcome: input.outcome ?? null,
				attempt: input.attempt,
				failureReason: input.failureReason ?? null,
				handoverNotes: input.handoverNotes ?? null,
			});

			const taskId = input.taskId ?? null;

			if (input.state === "running" && taskId) {
				await deps.task.transitionToInProgress(tx, taskId, ctx.now);
				await deps.attempt.markRunning(tx, taskId, ctx.actor, ctx.now);
			}

			if (input.state === "ended" && taskId) {
				const outcome = input.outcome ?? "completed";
				const attemptStatus: "completed" | "failed" | "cancelled" =
					outcome === "completed" ? "completed" : outcome === "stopped" ? "cancelled" : "failed";
				await deps.attempt.markEnded(tx, taskId, ctx.actor, attemptStatus, ctx.now);
				const tokensJson = input.tokensJson ?? null;
				if (tokensJson && tokensJson !== "null") {
					await deps.task.mergeTokens(tx, taskId, tokensJson, ctx.now);
				}
			}

			return row;
		});

		return { ok: true, data: session };
	}

	async function searchSessionsRun(
		ctx: ActionContext,
		input: SearchSessionsInput,
	): Promise<ActionResult<ServerSession[]>> {
		const rows = await sessionDb.searchSessions(ctx.db, {
			taskId: input.taskId,
			threadId: input.threadId,
			agentId: input.agentId,
			state: input.state,
			limit: input.limit,
		});
		return { ok: true, data: rows };
	}

	return [
		{ declaration: editSession, run: editSessionRun } as Action,
		{ declaration: searchSessionsDeclaration, run: searchSessionsRun } as Action,
	];
}

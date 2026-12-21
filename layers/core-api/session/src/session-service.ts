/**
 * Session service: owns the `agent_sessions` table.
 * The runner calls edit_session to push state; the team reads through search_sessions.
 */

import type { WriteExecutor } from "@hyperidle/db";
import { agentSessions } from "@hyperidle/db";
import type {
	SearchSessionsInput,
	ServerSession,
	ServerSessionOutcome,
	ServerSessionState,
} from "@hyperidle/domain-model";
import { and, desc, eq, isNotNull, sql } from "drizzle-orm";

export type SessionRow = typeof agentSessions.$inferSelect;

function toServerSession(row: SessionRow): ServerSession {
	return {
		id: row.id,
		agentId: row.agentId,
		taskId: row.taskId ?? null,
		threadId: row.threadId ?? null,
		state: row.state as ServerSessionState,
		outcome: (row.outcome ?? null) as ServerSessionOutcome | null,
		attempt: row.attempt,
		failureReason: row.failureReason ?? null,
		handoverNotes: row.handoverNotes ?? null,
		queuedAt: row.queuedAt ?? null,
		startedAt: row.startedAt ?? null,
		endedAt: row.endedAt ?? null,
	};
}

export async function getSession(
	exec: WriteExecutor,
	id: string,
): Promise<ServerSession | undefined> {
	const rows = await exec.select().from(agentSessions).where(eq(agentSessions.id, id)).limit(1);
	return rows[0] ? toServerSession(rows[0]) : undefined;
}

export async function upsertSession(
	exec: WriteExecutor,
	values: {
		readonly id: string;
		readonly agentId: string;
		readonly taskId?: string | null;
		readonly threadId?: string | null;
		readonly state: string;
		readonly outcome?: string | null;
		readonly attempt?: number;
		readonly failureReason?: string | null;
		readonly handoverNotes?: string | null;
		readonly reportId?: string;
	},
): Promise<{ session: ServerSession; applied: boolean }> {
	const now = new Date().toISOString();
	const rows = await exec
		.insert(agentSessions)
		.values({
			id: values.id,
			agentId: values.agentId,
			taskId: values.taskId ?? null,
			threadId: values.threadId ?? null,
			state: values.state,
			outcome: values.outcome ?? null,
			attempt: values.attempt ?? 1,
			failureReason: values.failureReason ?? null,
			handoverNotes: values.handoverNotes ?? null,
			queuedAt: values.state === "queued" ? now : null,
			startedAt: values.state === "running" ? now : null,
			endedAt: values.state === "ended" ? now : null,
			receivedReportIds: values.reportId ? [values.reportId] : [],
		})
		.onConflictDoNothing({ target: agentSessions.id })
		.returning();
	if (rows[0]) return { session: toServerSession(rows[0]), applied: true };

	// The caller holds this lock through the token and attempt updates in the same transaction.
	const [existing] = await exec
		.select()
		.from(agentSessions)
		.where(eq(agentSessions.id, values.id))
		.for("update");
	if (!existing) throw new Error(`upsertSession: no row for id=${values.id}`);
	if (
		existing.agentId !== values.agentId ||
		(existing.state === "ended" && values.state === "ended") ||
		(values.reportId && existing.receivedReportIds.includes(values.reportId))
	) {
		return { session: toServerSession(existing), applied: false };
	}

	// A late lifecycle report can carry tokens even after the session has ended.
	const stateUpdate =
		existing.state === "ended"
			? {}
			: {
					state: values.state,
					outcome: values.outcome,
					attempt: values.attempt,
					failureReason: values.failureReason,
					handoverNotes: values.handoverNotes,
					...(values.state === "running" ? { startedAt: now } : {}),
					...(values.state === "ended" ? { endedAt: now } : {}),
				};
	const [updated] = await exec
		.update(agentSessions)
		.set({
			...stateUpdate,
			receivedReportIds: values.reportId
				? [...existing.receivedReportIds, values.reportId]
				: existing.receivedReportIds,
		})
		.where(eq(agentSessions.id, values.id))
		.returning();
	if (!updated) throw new Error(`upsertSession: no updated row for id=${values.id}`);
	return { session: toServerSession(updated), applied: true };
}

export async function searchSessions(
	exec: WriteExecutor,
	filter: SearchSessionsInput,
	offset = 0,
): Promise<ServerSession[]> {
	const conds = [];
	if (filter.taskId !== undefined) conds.push(eq(agentSessions.taskId, filter.taskId));
	if (filter.threadId !== undefined) conds.push(eq(agentSessions.threadId, filter.threadId));
	if (filter.agentId !== undefined) conds.push(eq(agentSessions.agentId, filter.agentId));
	if (filter.state !== undefined) conds.push(eq(agentSessions.state, filter.state));
	if (filter.withHandoverNotes)
		conds.push(
			eq(agentSessions.state, "ended"),
			isNotNull(agentSessions.endedAt),
			isNotNull(agentSessions.handoverNotes),
		);

	const timestamp = filter.withHandoverNotes ? agentSessions.endedAt : agentSessions.queuedAt;
	const rows = await exec
		.select()
		.from(agentSessions)
		.where(conds.length > 0 ? and(...conds) : undefined)
		.orderBy(sql`${timestamp} DESC NULLS LAST`, desc(agentSessions.id))
		.limit(filter.limit ?? 50)
		.offset(offset);

	return rows.map(toServerSession);
}

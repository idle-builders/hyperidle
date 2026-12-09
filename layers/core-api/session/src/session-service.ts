/**
 * Session service: owns the `agent_sessions` table.
 * The runner calls edit_session to push state; the team reads through search_sessions.
 */

import type { WriteExecutor } from "@hyperidle/db";
import { agentSessions } from "@hyperidle/db";
import type {
	ServerSession,
	ServerSessionOutcome,
	ServerSessionState,
} from "@hyperidle/domain-model";
import { and, desc, eq, isNotNull, ne } from "drizzle-orm";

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
		readonly tokensJson?: string | null;
		readonly queuedAt?: string | null;
		readonly startedAt?: string | null;
		readonly endedAt?: string | null;
	},
): Promise<ServerSession> {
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
		})
		.onConflictDoUpdate({
			target: agentSessions.id,
			set: {
				state: values.state,
				...(values.outcome !== undefined ? { outcome: values.outcome } : {}),
				...(values.attempt !== undefined ? { attempt: values.attempt } : {}),
				...(values.failureReason !== undefined ? { failureReason: values.failureReason } : {}),
				...(values.handoverNotes !== undefined ? { handoverNotes: values.handoverNotes } : {}),
				...(values.state === "running" ? { startedAt: now } : {}),
				...(values.state === "ended" ? { endedAt: now } : {}),
			},
			// @lore: guard prevents a late detached queued/running report from reopening a session already ended by the retry give-up path.
			setWhere: ne(agentSessions.state, "ended"),
		})
		.returning();
	const row = rows[0];
	if (!row) {
		// setWhere guard blocked the update — session is already ended. Return it unchanged.
		const existing = await exec
			.select()
			.from(agentSessions)
			.where(eq(agentSessions.id, values.id))
			.limit(1);
		const existingRow = existing[0];
		if (!existingRow) throw new Error(`upsertSession: no row for id=${values.id}`);
		return toServerSession(existingRow);
	}
	return toServerSession(row);
}

export async function searchSessions(
	exec: WriteExecutor,
	filter: {
		readonly taskId?: string;
		readonly threadId?: string;
		readonly agentId?: string;
		readonly state?: string;
		readonly withHandoverNotes?: boolean;
		readonly limit?: number;
	},
): Promise<ServerSession[]> {
	const conds = [];
	if (filter.taskId) conds.push(eq(agentSessions.taskId, filter.taskId));
	if (filter.threadId) conds.push(eq(agentSessions.threadId, filter.threadId));
	if (filter.agentId) conds.push(eq(agentSessions.agentId, filter.agentId));
	if (filter.state) conds.push(eq(agentSessions.state, filter.state));
	if (filter.withHandoverNotes)
		conds.push(
			eq(agentSessions.state, "ended"),
			isNotNull(agentSessions.endedAt),
			isNotNull(agentSessions.handoverNotes),
		);

	const rows = await exec
		.select()
		.from(agentSessions)
		.where(conds.length > 0 ? and(...conds) : undefined)
		.orderBy(desc(filter.withHandoverNotes ? agentSessions.endedAt : agentSessions.queuedAt))
		.limit(filter.limit ?? 50);

	return rows.map(toServerSession);
}

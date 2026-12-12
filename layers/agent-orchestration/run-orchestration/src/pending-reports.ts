/**
 * DB helpers for pending session reports: reports that failed delivery to the server
 * and are queued for retry with exponential backoff.
 * The pending_session_reports table is owned by this service — read and write go through here.
 */

import { pendingSessionReports, type RunnerDb } from "@hyperidle/runner-db";
import { eq, lte } from "drizzle-orm";

export interface PendingReportRow {
	readonly sessionId: string;
	readonly agentId: string;
	readonly payloadJson: string;
	readonly createdAt: string;
	readonly nextRetryAt: string;
	readonly attemptCount: number;
}

/** Store a failed report for later retry. A later report for the same session replaces the earlier one. */
export async function persistPendingReport(
	db: RunnerDb,
	sessionId: string,
	agentId: string,
	payloadJson: string,
): Promise<void> {
	const now = new Date().toISOString();
	await db
		.insert(pendingSessionReports)
		.values({ sessionId, agentId, payloadJson, createdAt: now, nextRetryAt: now, attemptCount: 0 })
		.onConflictDoUpdate({
			target: pendingSessionReports.sessionId,
			set: { payloadJson, nextRetryAt: now, attemptCount: 0 },
		});
}

/** Load all reports whose retry time has arrived. */
export async function loadDuePendingReports(db: RunnerDb): Promise<PendingReportRow[]> {
	const now = new Date().toISOString();
	const rows = await db
		.select()
		.from(pendingSessionReports)
		.where(lte(pendingSessionReports.nextRetryAt, now));
	return rows;
}

/** Mark a report as successfully delivered by removing it. */
export async function deletePendingReport(db: RunnerDb, sessionId: string): Promise<void> {
	await db.delete(pendingSessionReports).where(eq(pendingSessionReports.sessionId, sessionId));
}

/** Exponential backoff: 5 s, 10 s, 20 s … capped at 5 min. */
export function computeNextRetryAt(attemptCount: number): string {
	const backoffMs = Math.min(5_000 * 2 ** attemptCount, 300_000);
	return new Date(Date.now() + backoffMs).toISOString();
}

/** Record a failed delivery attempt — update attempt count and next retry time. */
export async function recordPendingReportFailure(
	db: RunnerDb,
	sessionId: string,
	attemptCount: number,
): Promise<void> {
	const nextRetryAt = computeNextRetryAt(attemptCount);
	await db
		.update(pendingSessionReports)
		.set({ attemptCount: attemptCount + 1, nextRetryAt })
		.where(eq(pendingSessionReports.sessionId, sessionId));
}

import {
	type PendingSessionReport,
	pendingSessionReports,
	type RunnerDb,
} from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";

export async function persistPendingReport(
	db: RunnerDb,
	sessionId: string,
	agentId: string,
	payloadJson: string,
): Promise<void> {
	const now = new Date().toISOString();
	await db
		.insert(pendingSessionReports)
		.values({ sessionId, agentId, payloadJson, createdAt: now, nextRetryAt: now });
}

export function loadPendingReports(db: RunnerDb): Promise<PendingSessionReport[]> {
	return db.select().from(pendingSessionReports).orderBy(pendingSessionReports.sequence);
}

export async function deletePendingReport(db: RunnerDb, sequence: number): Promise<void> {
	await db.delete(pendingSessionReports).where(eq(pendingSessionReports.sequence, sequence));
}

export async function recordPendingReportFailure(
	db: RunnerDb,
	sequence: number,
	attemptCount: number,
): Promise<void> {
	const backoffMs = Math.min(5_000 * 2 ** attemptCount, 300_000);
	const nextRetryAt = new Date(Date.now() + backoffMs).toISOString();
	await db
		.update(pendingSessionReports)
		.set({ attemptCount: attemptCount + 1, nextRetryAt })
		.where(eq(pendingSessionReports.sequence, sequence));
}

/**
 * Face-owned wrappers for the pending-report query functions.
 * The service values live in @hyperidle/run-orchestration; wrapping them here
 * keeps them off the face's export surface while letting the runner import them
 * through @hyperidle/agent-orchestration (the only face it may reach).
 */
import {
	computeNextRetryAt as _computeNextRetryAt,
	deletePendingReport as _delete,
	loadDuePendingReports as _load,
	persistPendingReport as _persist,
	recordPendingReportFailure as _recordFailure,
	type PendingReportRow,
} from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";

export type { PendingReportRow };

export function persistPendingReport(
	db: RunnerDb,
	sessionId: string,
	agentId: string,
	payloadJson: string,
): Promise<void> {
	return _persist(db, sessionId, agentId, payloadJson);
}

export function loadDuePendingReports(db: RunnerDb): Promise<PendingReportRow[]> {
	return _load(db);
}

export function deletePendingReport(db: RunnerDb, sessionId: string): Promise<void> {
	return _delete(db, sessionId);
}

export function computeNextRetryAt(attemptCount: number): string {
	return _computeNextRetryAt(attemptCount);
}

export function recordPendingReportFailure(
	db: RunnerDb,
	sessionId: string,
	attemptCount: number,
): Promise<void> {
	return _recordFailure(db, sessionId, attemptCount);
}

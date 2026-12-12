/**
 * Face-owned wrappers for the pending-report query functions.
 * The service values live in @hyperidle/run-orchestration; wrapping them here
 * keeps them off the face's export surface while letting the runner import them
 * through @hyperidle/agent-orchestration (the only face it may reach).
 */
import {
	deletePendingReport as _delete,
	loadPendingReports as _load,
	persistPendingReport as _persist,
	recordPendingReportFailure as _recordFailure,
} from "@hyperidle/run-orchestration";
import type { PendingSessionReport, RunnerDb } from "@hyperidle/runner-db";

export function persistPendingReport(
	db: RunnerDb,
	sessionId: string,
	agentId: string,
	payloadJson: string,
): Promise<void> {
	return _persist(db, sessionId, agentId, payloadJson);
}

export function loadPendingReports(db: RunnerDb): Promise<PendingSessionReport[]> {
	return _load(db);
}

export function deletePendingReport(db: RunnerDb, sequence: number): Promise<void> {
	return _delete(db, sequence);
}

export function recordPendingReportFailure(
	db: RunnerDb,
	sequence: number,
	attemptCount: number,
): Promise<void> {
	return _recordFailure(db, sequence, attemptCount);
}

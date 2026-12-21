import type { SessionReportInput } from "@hyperidle/agent-orchestration";
import type { PendingSessionReport } from "@hyperidle/runner-db";

export interface PendingReportDelivery {
	load(): Promise<PendingSessionReport[]>;
	keyFor(agentId: string): string | undefined;
	send(input: SessionReportInput, key: string, reportId: string): Promise<boolean>;
	remove(sequence: number): Promise<void>;
	recordFailure(sequence: number, attemptCount: number): Promise<void>;
	stopping(): boolean;
}

/**
 * Send stored session reports in order. A session whose report is not due, has no key yet, or
 * fails to send holds back its later reports, so the server never sees them out of order.
 */
export async function deliverPendingReports(delivery: PendingReportDelivery): Promise<void> {
	const reports = await delivery.load();
	const blockedSessions = new Set<string>();
	const now = new Date().toISOString();
	for (const row of reports) {
		if (delivery.stopping()) break;
		if (blockedSessions.has(row.sessionId)) continue;
		const key = delivery.keyFor(row.agentId);
		if (!key || row.nextRetryAt > now) {
			blockedSessions.add(row.sessionId);
			continue;
		}
		const payload = JSON.parse(row.payloadJson) as Omit<
			SessionReportInput,
			"agentId" | "sessionId"
		>;
		const delivered = await delivery.send(
			{ agentId: row.agentId, sessionId: row.sessionId, ...payload },
			key,
			row.reportId,
		);
		if (delivered) {
			await delivery.remove(row.sequence);
		} else {
			await delivery.recordFailure(row.sequence, row.attemptCount);
			blockedSessions.add(row.sessionId);
		}
	}
}

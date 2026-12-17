/** Stored session reports reach the server in order, and a session that cannot send holds back its later reports. */

import type { PendingSessionReport } from "@hyperidle/runner-db";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { deliverPendingReports } from "../deliver-pending-reports.js";

const NOW = "2026-12-17T10:00:00.000Z";

function report(
	sequence: number,
	sessionId: string,
	overrides: Partial<PendingSessionReport> = {},
): PendingSessionReport {
	return {
		sequence,
		reportId: `report-${sequence}`,
		sessionId,
		agentId: "agent-held",
		payloadJson: JSON.stringify({ state: "ended", outcome: "completed" }),
		createdAt: NOW,
		nextRetryAt: NOW,
		attemptCount: 0,
		...overrides,
	};
}

async function deliver(
	rows: PendingSessionReport[],
	options: { failSequences?: number[]; stopAfterSends?: number; duringLoad?: () => void } = {},
) {
	const sent: number[] = [];
	const removed: number[] = [];
	const failed: Array<[number, number]> = [];
	const bySequence = new Map(rows.map((r) => [r.reportId, r.sequence]));
	await deliverPendingReports({
		load: async () => {
			options.duringLoad?.();
			return rows;
		},
		keyFor: (agentId) => (agentId === "agent-held" ? "agent-key" : undefined),
		send: async (_input, _key, reportId) => {
			const sequence = bySequence.get(reportId) ?? -1;
			sent.push(sequence);
			return !options.failSequences?.includes(sequence);
		},
		remove: async (sequence) => void removed.push(sequence),
		recordFailure: async (sequence, attemptCount) => void failed.push([sequence, attemptCount]),
		stopping: () => sent.length >= (options.stopAfterSends ?? Number.POSITIVE_INFINITY),
	});
	return { sent, removed, failed };
}

describe("deliverPendingReports", () => {
	beforeEach(() => vi.setSystemTime(new Date(NOW)));
	afterEach(() => vi.useRealTimers());

	test("sends and removes due reports in stored order", async () => {
		const result = await deliver([
			report(1, "session-a"),
			report(2, "session-a"),
			report(3, "session-b"),
		]);
		expect(result).toEqual({ sent: [1, 2, 3], removed: [1, 2, 3], failed: [] });
	});

	test("sends a report that becomes due while stored reports load", async () => {
		const dueAt = "2026-12-17T10:00:01.000Z";
		const result = await deliver([report(1, "session-a", { nextRetryAt: dueAt })], {
			duringLoad: () => vi.setSystemTime(new Date(dueAt)),
		});
		expect(result).toEqual({ sent: [1], removed: [1], failed: [] });
	});

	test("a failed send records the failure and holds back that session's later reports only", async () => {
		const result = await deliver(
			[report(1, "session-a", { attemptCount: 2 }), report(2, "session-a"), report(3, "session-b")],
			{ failSequences: [1] },
		);
		expect(result).toEqual({ sent: [1, 3], removed: [3], failed: [[1, 2]] });
	});

	test.for([
		{
			why: "not due yet",
			blocker: report(1, "session-a", { nextRetryAt: "2026-12-17T11:00:00.000Z" }),
		},
		{
			why: "no key for its agent",
			blocker: report(1, "session-a", { agentId: "agent-elsewhere" }),
		},
	])(
		"a report that is $why is skipped along with its session's later reports",
		async ({ blocker }) => {
			const result = await deliver([blocker, report(2, "session-a"), report(3, "session-b")]);
			expect(result).toEqual({ sent: [3], removed: [3], failed: [] });
		},
	);

	test("stopping ends the sweep before the next report", async () => {
		const result = await deliver([report(1, "session-a"), report(2, "session-b")], {
			stopAfterSends: 1,
		});
		expect(result.sent).toEqual([1]);
	});
});

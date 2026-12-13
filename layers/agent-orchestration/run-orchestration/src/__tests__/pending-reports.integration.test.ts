import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createAndMigrateRunnerDb, type PendingSessionReport } from "@hyperidle/runner-db";
import { expect, test } from "vitest";
import {
	deletePendingReport,
	loadPendingReports,
	persistPendingReport,
	recordPendingReportFailure,
} from "../pending-reports.js";

test("pending reports retain their order, delivery IDs and retry schedule across a restart", async () => {
	const dir = await mkdtemp(join(tmpdir(), "pending-reports-"));
	const queued = JSON.stringify({ state: "queued", tokensJson: '{"input":100}' });
	const ended = JSON.stringify({ state: "ended", outcome: "completed" });
	try {
		const first = await createAndMigrateRunnerDb(dir);
		let scheduled: PendingSessionReport[];
		try {
			await persistPendingReport(first.db, "session", "agent", queued);
			await persistPendingReport(first.db, "session", "agent", ended);
			const [head, tail] = await loadPendingReports(first.db);
			expect([head?.payloadJson, tail?.payloadJson]).toEqual([queued, ended]);
			const firstFailure = Date.now();
			await recordPendingReportFailure(first.db, head!.sequence, head!.attemptCount);
			const [delayed] = await loadPendingReports(first.db);
			expect(Date.parse(delayed!.nextRetryAt)).toBeGreaterThanOrEqual(firstFailure + 5_000);

			const secondFailure = Date.now();
			await recordPendingReportFailure(first.db, delayed!.sequence, delayed!.attemptCount);
			scheduled = await loadPendingReports(first.db);
			expect(Date.parse(scheduled[0]!.nextRetryAt)).toBeGreaterThanOrEqual(secondFailure + 10_000);
			expect(scheduled[0]).toMatchObject({ reportId: head!.reportId, attemptCount: 2 });
			expect(scheduled[1]).toEqual(tail);
		} finally {
			await first.close();
		}

		const restarted = await createAndMigrateRunnerDb(dir);
		try {
			expect(await loadPendingReports(restarted.db)).toEqual(scheduled);
			await deletePendingReport(restarted.db, scheduled[0]!.sequence);
			expect(await loadPendingReports(restarted.db)).toEqual(scheduled.slice(1));
		} finally {
			await restarted.close();
		}
	} finally {
		await rm(dir, { recursive: true, force: true });
	}
});

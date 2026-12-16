import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { createTestDb } from "../__testing__/test-utils.js";

describe("migrations bring a fresh database to the current schema", () => {
	test("applies migrations to a fresh in-memory PGlite database", async ({ db }) => {
		// `_l1_snapshot_*` tables are migration artifacts, excluded from the canonical table list.
		const result = await db.execute(
			`SELECT tablename AS name FROM pg_tables WHERE schemaname = 'public' AND tablename NOT LIKE '_l1_snapshot_%' ORDER BY tablename` as Parameters<
				typeof db.execute
			>[0],
		);
		const tableNames = (result as { rows: Array<{ name: string }> }).rows.map((r) => r.name);

		expect(tableNames).toEqual(
			expect.arrayContaining([
				"users",
				"documents",
				"follows",
				"messages",
				"tasks",
				"teams",
				"threads",
				"workflows",
			]),
		);
		expect(tableNames.length).toBeGreaterThanOrEqual(12);
	});

	test("migration is idempotent (running twice does not error)", { timeout: 60_000 }, async () => {
		const handle = await createTestDb();
		try {
			await handle.runMigrations();

			const result = await handle.db.execute(
				`SELECT COUNT(*) AS n FROM pg_tables WHERE schemaname = 'public'` as Parameters<
					typeof handle.db.execute
				>[0],
			);
			const rows = (result as { rows: Array<{ n: string | number }> }).rows;
			expect(Number(rows[0]?.n)).toBeGreaterThanOrEqual(14);
		} finally {
			await handle.close();
		}
	});
});

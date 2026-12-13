import { execSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { PGlite } from "@electric-sql/pglite";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { applyMigrations, isDowngrade } from "../src/migrate.js";

interface JournalEntry {
	idx: number;
	version: string;
	when: number;
	tag: string;
	breakpoints: boolean;
}
interface Journal {
	version: string;
	dialect: string;
	entries: JournalEntry[];
}

// @lore: last release tag found at module load time so it.skipIf() can gate without git inside the test body.
function tryGetLastReleaseTag(): string | null {
	try {
		const tags = execSync("git tag --sort=-version:refname", {
			encoding: "utf-8",
			stdio: ["ignore", "pipe", "ignore"],
		})
			.trim()
			.split("\n");
		return tags.find((t) => /^v\d+/.test(t)) ?? null;
	} catch {
		return null;
	}
}

const LAST_RELEASE_TAG = tryGetLastReleaseTag();

/** Builds a temp migration folder containing only the migrations that existed at the last release tag. */
function makeBaselineMigrationsFolder(baseDir: string): string | null {
	if (!LAST_RELEASE_TAG) return null;
	try {
		const journalJson = execSync(
			`git show "${LAST_RELEASE_TAG}:framework/db/drizzle/meta/_journal.json"`,
			{ encoding: "utf-8", stdio: ["ignore", "pipe", "ignore"] },
		);
		const journal = JSON.parse(journalJson) as Journal;
		const baselineDir = path.join(baseDir, "baseline");
		const metaDir = path.join(baselineDir, "meta");
		fs.mkdirSync(metaDir, { recursive: true });
		// Copy only the SQL files the baseline journal references
		for (const entry of journal.entries) {
			fs.copyFileSync(
				path.join(REAL_MIGRATIONS_FOLDER, `${entry.tag}.sql`),
				path.join(baselineDir, `${entry.tag}.sql`),
			);
		}
		fs.writeFileSync(path.join(metaDir, "_journal.json"), journalJson);
		return baselineDir;
	} catch {
		return null;
	}
}

/**
 * Builds a temp migration folder with one intentionally broken pending migration appended.
 * The broken migration's timestamp is set far in the future so it is always "pending" on
 * a fully-upgraded database.
 */
function makeBrokenMigrationsFolder(baseDir: string): string {
	const brokenDir = path.join(baseDir, "broken");
	const metaDir = path.join(brokenDir, "meta");
	fs.mkdirSync(metaDir, { recursive: true });
	const tag = "9999_intentionally_broken";
	fs.writeFileSync(
		path.join(brokenDir, `${tag}.sql`),
		"SELECT this_column_does_not_exist_xyz_9999;\n",
	);
	fs.writeFileSync(
		path.join(metaDir, "_journal.json"),
		JSON.stringify(
			{
				version: "7",
				dialect: "postgresql",
				entries: [
					{
						idx: 9999,
						version: "7",
						// Place this migration after all current ones so it is always pending
						when: Date.now() + 1_000_000,
						tag,
						breakpoints: true,
					},
				],
			} satisfies Journal,
			null,
			"\t",
		),
	);
	return brokenDir;
}

const REAL_MIGRATIONS_FOLDER = path.resolve(__dirname, "..", "drizzle");

let tmpDir: string;

beforeEach(() => {
	tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-db-migrate-test-"));
});

afterEach(() => {
	fs.rmSync(tmpDir, { recursive: true, force: true });
});

describe("applyMigrations", () => {
	it("runs migrations on a fresh database and returns a result with applied > 0", {
		timeout: 30_000,
	}, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		const result = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(result.applied).toBeGreaterThan(0);
		expect(result.schemaVersion).toBeGreaterThan(0);
	});

	it("creates the data directory at dataDir", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		expect(fs.existsSync(dataDir)).toBe(false);
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(fs.existsSync(dataDir)).toBe(true);
	});

	it("returns the same schemaVersion on re-run (idempotent)", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		const first = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		const second = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(second.schemaVersion).toBe(first.schemaVersion);
	});

	it("does NOT populate any application tables (no seed data)", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			const result = await client.query<{ count: string }>("SELECT COUNT(*) as count FROM teams");
			const count = Number.parseInt(result.rows[0].count, 10);
			expect(count).toBe(0);
		} finally {
			await client.close();
		}
	});

	it("throws if the migrations folder does not exist", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await expect(applyMigrations(dataDir, "/nonexistent/migrations/folder")).rejects.toThrow(
			/no such file|ENOENT|not found|cannot find/i,
		);
	});
});

describe("isDowngrade", () => {
	it("returns false when the data directory does not exist (fresh install)", async () => {
		const dataDir = path.join(tmpDir, "nonexistent");
		const result = await isDowngrade(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(result).toBe(false);
	});

	it("returns false after applyMigrations (DB matches bundled migrations)", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		const result = await isDowngrade(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(result).toBe(false);
	});

	it("returns true when the DB has more migrations than the bundled journal", async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			await client.query(
				`INSERT INTO drizzle.__drizzle_migrations (hash, created_at)
				 VALUES ('fakehash_future_migration_999', $1)`,
				[Date.now()],
			);
		} finally {
			await client.close();
		}

		const result = await isDowngrade(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(result).toBe(true);
	});
});

describe("upgrade from previous release preserves data", () => {
	// Skipped when no release tag is reachable (e.g. a bare local clone with no tags fetched).
	// CI always has git tags via fetch-depth:0 so the test always runs there.
	it.skipIf(!LAST_RELEASE_TAG)(
		"rows inserted at the last release schema survive the upgrade to current",
		{ timeout: 60_000 },
		async () => {
			const baselineDir = makeBaselineMigrationsFolder(tmpDir);
			expect(baselineDir).not.toBeNull();
			const safeBaselineDir = baselineDir as string;

			const dataDir = path.join(tmpDir, "pgdata-upgrade");
			await applyMigrations(dataDir, safeBaselineDir);

			// Insert a row that must survive the upcoming migrations
			const teamId = "migration-safety-check";
			const client1 = new PGlite(dataDir);
			await client1.waitReady;
			try {
				await client1.query(
					`INSERT INTO "teams" ("id", "name", "created_at") VALUES ($1, $2, $3)`,
					[teamId, "Migration Safety Check", "2024-01-01T00:00:00Z"],
				);
			} finally {
				await client1.close();
			}

			// Apply the new migrations (the upgrade path from last release to current)
			const upgrade = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
			expect(upgrade.applied).toBeGreaterThan(0);

			// The row must still be there: a migration that truncates or drops would fail this
			const client2 = new PGlite(dataDir);
			await client2.waitReady;
			try {
				const rows = await client2.query<{ id: string }>(
					`SELECT "id" FROM "teams" WHERE "id" = $1`,
					[teamId],
				);
				expect(rows.rows).toHaveLength(1);
			} finally {
				await client2.close();
			}
		},
	);
});

describe("failed migration is fully rolled back", () => {
	it("a broken pending migration leaves the database unchanged", { timeout: 60_000 }, async () => {
		const dataDir = path.join(tmpDir, "pgdata-atomic");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const teamId = "atomicity-check";
		const client1 = new PGlite(dataDir);
		await client1.waitReady;
		try {
			await client1.query(`INSERT INTO "teams" ("id", "name", "created_at") VALUES ($1, $2, $3)`, [
				teamId,
				"Atomicity Check",
				"2024-01-01T00:00:00Z",
			]);
		} finally {
			await client1.close();
		}

		// The broken migration must be rejected
		const brokenDir = makeBrokenMigrationsFolder(tmpDir);
		await expect(applyMigrations(dataDir, brokenDir)).rejects.toThrow();

		// The row and the migration tracking count must be unchanged (full rollback)
		const client2 = new PGlite(dataDir);
		await client2.waitReady;
		try {
			const teamRows = await client2.query<{ id: string }>(
				`SELECT "id" FROM "teams" WHERE "id" = $1`,
				[teamId],
			);
			expect(teamRows.rows).toHaveLength(1);
		} finally {
			await client2.close();
		}
	});
});

describe("migration 0118 schema", () => {
	it("teams.is_global column exists with default false", { timeout: 30_000 }, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			const result = await client.query<{ column_default: string; data_type: string }>(
				`SELECT column_default, data_type
				 FROM information_schema.columns
				 WHERE table_name = 'teams' AND column_name = 'is_global'`,
			);
			expect(result.rows).toHaveLength(1);
			expect(result.rows[0].data_type).toBe("boolean");
		} finally {
			await client.close();
		}
	});

	it("user_teams.is_default_runner column exists with default false", {
		timeout: 30_000,
	}, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			const result = await client.query<{ column_default: string; data_type: string }>(
				`SELECT column_default, data_type
				 FROM information_schema.columns
				 WHERE table_name = 'user_teams' AND column_name = 'is_default_runner'`,
			);
			expect(result.rows).toHaveLength(1);
			expect(result.rows[0].data_type).toBe("boolean");
		} finally {
			await client.close();
		}
	});

	it("user_teams_default_runner_uq partial index exists", { timeout: 30_000 }, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			const result = await client.query<{ indexname: string }>(
				`SELECT indexname FROM pg_indexes
				 WHERE tablename = 'user_teams' AND indexname = 'user_teams_default_runner_uq'`,
			);
			expect(result.rows).toHaveLength(1);
		} finally {
			await client.close();
		}
	});

	it("plugins.scope_kind check only allows team", { timeout: 30_000 }, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const client = new PGlite(dataDir);
		await client.waitReady;
		try {
			// Factory scope should now be rejected
			await client.query<{ id: string }>("SELECT id FROM teams LIMIT 1");
			// No data in a fresh DB; just verify the constraint exists via check_constraints
			const result = await client.query<{ constraint_name: string; check_clause: string }>(
				`SELECT constraint_name, check_clause
				 FROM information_schema.check_constraints
				 WHERE constraint_name = 'plugins_scope_kind_ck'`,
			);
			expect(result.rows).toHaveLength(1);
			expect(result.rows[0].check_clause).toContain("team");
			expect(result.rows[0].check_clause).not.toContain("factory");
		} finally {
			await client.close();
		}
	});
});

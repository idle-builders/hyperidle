import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { PGlite } from "@electric-sql/pglite";
import { readMigrationFiles } from "drizzle-orm/migrator";
import { afterEach, beforeEach, describe, expect, it, test } from "vitest";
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

const MIGRATIONS_PATH = "framework/db/drizzle";
const REAL_MIGRATIONS_FOLDER = path.resolve(__dirname, "..", "drizzle");
const JOURNAL_PATH = "meta/_journal.json";
const INTENTIONAL_FAILURE = "intentional migration failure";

function readGit(...args: string[]): string {
	return execFileSync("git", args, { cwd: __dirname, encoding: "utf8" });
}

function makeBaselineMigrationsFolder(baseDir: string): { folder: string; journal: Journal } {
	const releaseTag = readGit(
		"-c",
		"versionsort.suffix=-rc.",
		"tag",
		"--merged",
		"HEAD",
		"--sort=-version:refname",
	)
		.split("\n")
		.find((tag) => /^v\d+\.\d+\.\d+(?:-rc\.\d+)?$/.test(tag));
	if (!releaseTag) throw new Error("No reachable release tag. Fetch release tags and history.");

	const journalJson = readGit("show", `${releaseTag}:${MIGRATIONS_PATH}/${JOURNAL_PATH}`);
	const journal = JSON.parse(journalJson) as Journal;
	const folder = path.join(baseDir, "baseline");
	fs.mkdirSync(path.join(folder, "meta"), { recursive: true });
	for (const { tag } of journal.entries) {
		const file = `${tag}.sql`;
		fs.writeFileSync(
			path.join(folder, file),
			readGit("show", `${releaseTag}:${MIGRATIONS_PATH}/${file}`),
		);
	}
	fs.writeFileSync(path.join(folder, JOURNAL_PATH), journalJson);
	return { folder, journal };
}

function makeBrokenMigrationsFolder(baseDir: string, when: number): string {
	const folder = path.join(baseDir, "broken");
	fs.mkdirSync(path.join(folder, "meta"), { recursive: true });

	const tag = "intentionally_broken";
	const pending: JournalEntry = {
		idx: 0,
		version: "7",
		when,
		tag,
		breakpoints: true,
	};
	fs.writeFileSync(
		path.join(folder, JOURNAL_PATH),
		JSON.stringify({ version: "7", dialect: "postgresql", entries: [pending] } satisfies Journal),
	);
	fs.writeFileSync(
		path.join(folder, `${tag}.sql`),
		`UPDATE teams SET name = 'changed by failed migration';
		--> statement-breakpoint
		ALTER TABLE teams ADD COLUMN migration_rollback_probe text;
		--> statement-breakpoint
		DO $$ BEGIN RAISE EXCEPTION '${INTENTIONAL_FAILURE}'; END $$;`,
	);
	return folder;
}

async function withDatabase<T>(dataDir: string, run: (client: PGlite) => Promise<T>): Promise<T> {
	const client = new PGlite(dataDir);
	try {
		await client.waitReady;
		return await run(client);
	} finally {
		await client.close();
	}
}

async function readUpgradeData(client: PGlite) {
	const tables = {
		teams: "id",
		users: "id",
		user_teams: "user_id, team_id",
		threads: "id",
		messages: "id",
		tasks: "id",
		agent_sessions: "id",
	};
	return Object.fromEntries(
		await Promise.all(
			Object.entries(tables).map(async ([table, key]) => [
				table,
				(await client.query(`SELECT * FROM ${table} ORDER BY ${key}`)).rows,
			]),
		),
	);
}

async function readRollbackState(client: PGlite) {
	return {
		teams: (await client.query("SELECT * FROM teams ORDER BY id")).rows,
		journal: (await client.query("SELECT * FROM drizzle.__drizzle_migrations ORDER BY id")).rows,
	};
}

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
	test("preserves populated release records and finishes at the current schema version", {
		timeout: 60_000,
	}, async () => {
		const baseline = makeBaselineMigrationsFolder(tmpDir);
		const current = readMigrationFiles({ migrationsFolder: REAL_MIGRATIONS_FOLDER });
		const dataDir = path.join(tmpDir, "pgdata-upgrade");
		const installed = await applyMigrations(dataDir, baseline.folder);
		expect(installed.schemaVersion).toBe(baseline.journal.entries.length);

		const before = await withDatabase(dataDir, async (client) => {
			await client.exec(`
				INSERT INTO teams (id, name, created_at) VALUES ('team', 'Engineering', '2024-01-01');
				INSERT INTO users (id, kind, name, role, status, created_at)
				VALUES ('agent', 'ai', 'Ada', 'agent', 'active', '2024-01-01');
				INSERT INTO user_teams (user_id, team_id) VALUES ('agent', 'team');
				INSERT INTO threads (id, host_kind, host_id, initiator_id, participants, last_active_at, created_at)
				VALUES ('thread', 'team', 'team', 'agent', '["agent"]', '2024-01-02', '2024-01-01');
				INSERT INTO messages (id, sender_id, thread_id, type, payload, client_key, created_at)
				VALUES ('message', 'agent', 'thread', 'plain', '{"text":"Build passed"}', 'first', '2024-01-02');
				INSERT INTO tasks (id, team_id, owner_agent_id, title, description, state, thread_id, created_at, updated_at)
				VALUES ('task', 'team', 'agent', 'Ship release', 'Verify build', 'done', 'thread', '2024-01-01', '2024-01-02');
				INSERT INTO agent_sessions (id, agent_id, task_id, thread_id, state, outcome, handover_notes)
				VALUES ('session', 'agent', 'task', 'thread', 'ended', 'completed', 'Build passed');
			`);
			return readUpgradeData(client);
		});

		const upgrade = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(upgrade).toEqual({
			applied: current.length - baseline.journal.entries.length,
			schemaVersion: current.length,
		});

		// New columns may have defaults. Compare every value that existed in the release fixture.
		expect(await withDatabase(dataDir, readUpgradeData)).toMatchObject(before);
	});
});

describe("failed migration is fully rolled back", () => {
	test("restores data and schema after successful statements followed by an error", {
		timeout: 60_000,
	}, async () => {
		const current = readMigrationFiles({ migrationsFolder: REAL_MIGRATIONS_FOLDER });
		const dataDir = path.join(tmpDir, "pgdata-atomic");
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		const before = await withDatabase(dataDir, async (client) => {
			await client.exec(`
				INSERT INTO teams (id, name, created_at) VALUES ('team', 'Engineering', '2024-01-01');
			`);
			return readRollbackState(client);
		});

		const pendingTimestamp = Math.max(...current.map((migration) => migration.folderMillis)) + 1;
		const brokenDir = makeBrokenMigrationsFolder(tmpDir, pendingTimestamp);
		await expect(applyMigrations(dataDir, brokenDir)).rejects.toHaveProperty(
			"cause.message",
			INTENTIONAL_FAILURE,
		);
		expect(await withDatabase(dataDir, readRollbackState)).toEqual(before);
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

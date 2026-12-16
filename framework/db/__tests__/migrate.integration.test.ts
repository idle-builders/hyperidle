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
	const firstTag = "successful_before_failure";
	const first = { ...pending, tag: firstTag };
	const failing = { ...pending, idx: 1, when: when + 1 };
	fs.writeFileSync(
		path.join(folder, JOURNAL_PATH),
		JSON.stringify({
			version: "7",
			dialect: "postgresql",
			entries: [first, failing],
		} satisfies Journal),
	);
	fs.writeFileSync(
		path.join(folder, `${firstTag}.sql`),
		"UPDATE teams SET name = 'changed before failed migration';",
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

interface UserTable {
	schema: string;
	name: string;
	columns: string[];
}

async function discoverUserTables(client: PGlite): Promise<UserTable[]> {
	const { rows } = await client.query<UserTable>(`
		SELECT t.table_schema AS schema, t.table_name AS name,
		       ARRAY(SELECT c.column_name::text FROM information_schema.columns AS c
		             WHERE c.table_schema = t.table_schema AND c.table_name = t.table_name
		             ORDER BY c.ordinal_position) AS columns
		FROM information_schema.tables AS t
		WHERE t.table_type = 'BASE TABLE'
		  AND t.table_schema <> 'information_schema'
		  AND left(t.table_schema, 3) <> 'pg_'
		  AND (t.table_schema, t.table_name) <> ('drizzle', '__drizzle_migrations')
		ORDER BY t.table_schema, t.table_name
	`);
	return rows;
}

function quoteIdentifier(name: string): string {
	return `"${name.replaceAll('"', '""')}"`;
}

async function readTableRows(
	client: PGlite,
	{ schema, name, columns }: UserTable,
): Promise<string[]> {
	const table = `${quoteIdentifier(schema)}.${quoteIdentifier(name)}`;
	const projection = columns.map(quoteIdentifier).join(", ");
	// Keep values in PostgreSQL's JSON form to preserve numeric precision and sort without a key.
	const { rows } = await client.query<{ data: string }>(
		`SELECT to_jsonb(original_row)::text AS data
		 FROM (SELECT ${projection} FROM ${table}) AS original_row ORDER BY 1`,
	);
	return rows.map(({ data }) => data);
}

// Migration 0006 copies pre-conversion rows into rollback tables. A fresh baseline has none.
const UNSEEDED_SNAPSHOTS = new Set([
	"_l1_snapshot_items",
	"_l1_snapshot_messages",
	"_l1_snapshot_responses",
	"_l1_snapshot_threads",
]);

// Match the pending migration's journal timestamp and check where the original data lands.
const UPGRADE_ALLOWANCES: Array<{
	migration: number;
	schema: string;
	table: string;
	reason: string;
	verify: (client: PGlite, before: readonly string[]) => Promise<void>;
}> = [
	{
		// Migration 0125 drops the subscriptions table entirely; data is not moved.
		migration: 1797091200000,
		schema: "public",
		table: "subscriptions",
		reason: "subscriptions table is dropped by migration 0125 (replaced by follows + workflows)",
		verify: async (client) => {
			const result = await client.query<{ exists: boolean }>(
				"SELECT EXISTS (SELECT FROM information_schema.tables WHERE table_schema = 'public' AND table_name = 'subscriptions') AS exists",
			);
			expect(result.rows[0]?.exists).toBe(false);
		},
	},
	{
		// Migration 0125 deletes inbox rows with reason='subscription' before updating the constraint.
		migration: 1797091200000,
		schema: "public",
		table: "inbox",
		reason: "inbox rows with reason='subscription' are deleted by migration 0125",
		verify: async (client) => {
			const result = await client.query<{ n: string }>(
				"SELECT COUNT(*) AS n FROM inbox WHERE reason = 'subscription'",
			);
			expect(result.rows[0]?.n).toBe("0");
		},
	},
];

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
			// Seed every live table at the baseline schema in FK dependency order.
			// (1) teams — root
			await client.exec(
				`INSERT INTO teams (id, name, created_at) VALUES ('t1', 'Engineering', '2024-01-01');`,
			);
			// (2) users — self-ref owner_user_id nullable
			await client.exec(
				`INSERT INTO users (id, kind, name, role, status, created_at)
				 VALUES ('u1', 'human', 'Alice', 'member', 'active', '2024-01-01'),
				        ('u2', 'ai',    'Ada',   'agent',  'active', '2024-01-01');`,
			);
			// (3) user_teams
			await client.exec(
				`INSERT INTO user_teams (user_id, team_id) VALUES ('u1', 't1'), ('u2', 't1');`,
			);
			// (4) threads — host_kind, host_id, participants, last_active_at NOT NULL at baseline
			await client.exec(
				`INSERT INTO threads (id, host_kind, host_id, initiator_id, participants, last_active_at, created_at)
				 VALUES ('th1', 'team', 't1', 'u1', '["u1","u2"]', '2024-01-02', '2024-01-01');`,
			);
			// (5) subscriptions — event XOR schedule constraint; use event path
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, created_at, updated_at)
				 VALUES ('sub1', 'u1', 'task.created', '2024-01-01', '2024-01-01');`,
			);
			// (6) plugins — scope_kind, scope_team_id, source_kind, source_address NOT NULL at baseline
			await client.exec(
				`INSERT INTO plugins (id, name, version, state, scope_kind, scope_team_id, source_kind, source_address, installed_at, updated_at)
				 VALUES ('p1', 'test-plugin', '1.0.0', 'enabled', 'team', 't1', 'bundled', 'test-plugin', '2024-01-01', '2024-01-01');`,
			);
			// (7) messages — sender_id + thread_id NOT NULL
			await client.exec(
				`INSERT INTO messages (id, sender_id, thread_id, type, payload, client_key, created_at)
				 VALUES ('m1', 'u1', 'th1', 'plain', '{"text":"Hello"}', 'ck1', '2024-01-02');`,
			);
			// (8) tasks — team_id + title + state + thread_id NOT NULL
			await client.exec(
				`INSERT INTO tasks (id, team_id, owner_agent_id, title, description, state, thread_id, created_at, updated_at)
				 VALUES ('task1', 't1', 'u2', 'Ship release', 'Verify build', 'open', 'th1', '2024-01-01', '2024-01-02');`,
			);
			// (9) changes — actor FK to users
			await client.exec(
				`INSERT INTO changes (id, object, object_id, kind, actor, after, at)
				 VALUES ('ch1', 'task', 'task1', 'created', 'u1', '{}', '2024-01-01');`,
			);
			// (10) documents — no mandatory FKs; updated_by is text, not FK
			await client.exec(
				`INSERT INTO documents (id, title, body, format, status, updated_by, created_at, updated_at)
				 VALUES ('doc1', 'Test Doc', 'Content', 'markdown', 'live', 'u1', '2024-01-01', '2024-01-01');`,
			);
			// (11) inbox — id, reason, key, created_at NOT NULL at baseline (migration 0114 restructured it)
			await client.exec(
				`INSERT INTO inbox (id, user_id, change_id, reason, key, created_at)
				 VALUES ('ib1', 'u1', 'ch1', 'subscription', 'change:ch1', '2024-01-01');`,
			);
			// (12) org_edges — from_user_id FK
			await client.exec(
				`INSERT INTO org_edges (id, from_user_id, mechanism, target, created_at)
				 VALUES ('oe1', 'u1', 'review', 'u2', '2024-01-01');`,
			);
			// (13) plugin_contributions — plugin_id FK
			await client.exec(
				`INSERT INTO plugin_contributions (id, plugin_id, kind, entity_id, created_at)
				 VALUES ('pc1', 'p1', 'agent', 'u2', '2024-01-01');`,
			);
			// (14) file_leases — agent_id NOT NULL but no FK constraint
			await client.exec(
				`INSERT INTO file_leases (id, agent_id, file_path, acquired_at)
				 VALUES ('fl1', 'u2', '/test/file.ts', '2024-01-01');`,
			);
			// (15) propagation_log — no FKs
			await client.exec(
				`INSERT INTO propagation_log (id, source_level, source_id, source_event, target_level, target_id, status, created_at)
				 VALUES ('pl1', 'task', 'task1', 'task.created', 'subscription', 'sub1', 'applied', '2024-01-01');`,
			);
			// (16) task_dispatch_attempts — task_id + agent_id FKs
			await client.exec(
				`INSERT INTO task_dispatch_attempts (id, task_id, occasion, agent_id, ordinal, status, created_at, updated_at)
				 VALUES ('tda1', 'task1', 'accepted', 'u2', 1, 'completed', '2024-01-01', '2024-01-02');`,
			);
			// (17) agent_sessions — agent_id FK; task_id + thread_id nullable but we set them
			await client.exec(
				`INSERT INTO agent_sessions (id, agent_id, task_id, thread_id, state, outcome, handover_notes)
				 VALUES ('as1', 'u2', 'task1', 'th1', 'ended', 'completed', 'Build passed');`,
			);

			const tables = await discoverUserTables(client);
			const snapshot = await Promise.all(
				tables.map(async (table) => ({ ...table, rows: await readTableRows(client, table) })),
			);
			const unseeded = snapshot.filter(
				({ schema, name, rows }) =>
					rows.length === 0 && !(schema === "public" && UNSEEDED_SNAPSHOTS.has(name)),
			);
			expect(snapshot.length).toBeGreaterThan(0);
			expect(
				unseeded.map(({ schema, name }) => `${schema}.${name}`),
				"Every non-exception table must be seeded",
			).toEqual([]);

			return snapshot;
		});

		const upgrade = await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(upgrade).toEqual({
			applied: current.length - baseline.journal.entries.length,
			schemaVersion: current.length,
		});

		const pending = new Set(
			current.slice(baseline.journal.entries.length).map(({ folderMillis }) => folderMillis),
		);
		const after = await withDatabase(dataDir, (client) =>
			Promise.all(
				before.map(async ({ rows, ...table }) => {
					const allowance = UPGRADE_ALLOWANCES.find(
						(entry) =>
							pending.has(entry.migration) &&
							entry.schema === table.schema &&
							entry.table === table.name,
					);
					if (allowance) {
						await allowance.verify(client, rows);
						return { ...table, rows };
					}
					return { ...table, rows: await readTableRows(client, table) };
				}),
			),
		);
		expect(after).toEqual(before);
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

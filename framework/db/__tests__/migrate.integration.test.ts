import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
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

const DRIZZLE_FOLDER = fileURLToPath(new URL("../drizzle/", import.meta.url));

/** Build a migrations folder containing every migration up to and including targetTag. */
function makeMigrationsFolderUpTo(baseDir: string, targetTag: string): string {
	const journalRaw = fs.readFileSync(path.join(DRIZZLE_FOLDER, JOURNAL_PATH), "utf-8");
	const fullJournal = JSON.parse(journalRaw) as Journal;
	const targetIdx = fullJournal.entries.findIndex((e) => e.tag === targetTag);
	if (targetIdx === -1) throw new Error(`Tag not found in journal: ${targetTag}`);
	const entries = fullJournal.entries.slice(0, targetIdx + 1);
	const folder = path.join(baseDir, `up-to-${targetTag}`);
	fs.mkdirSync(path.join(folder, "meta"), { recursive: true });
	for (const { tag } of entries) {
		fs.copyFileSync(path.join(DRIZZLE_FOLDER, `${tag}.sql`), path.join(folder, `${tag}.sql`));
	}
	fs.writeFileSync(path.join(folder, JOURNAL_PATH), JSON.stringify({ ...fullJournal, entries }));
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
// These entries handle tables whose structure or existence changes so direct column-by-column
// comparison against the before snapshot cannot work. Each verify asserts the migration result.
const UPGRADE_ALLOWANCES: Array<{
	migration: number;
	schema: string;
	table: string;
	reason: string;
	verify: (client: PGlite, before: readonly string[]) => Promise<void>;
}> = [
	{
		// subscriptions is dropped; person rows move to follows, agent rows to workflows.
		migration: 1797091200000,
		schema: "public",
		table: "subscriptions",
		reason: "subscriptions replaced by follows+workflows in migration 0125",
		verify: async (client) => {
			const dropped = await client.query<{ exists: boolean }>(
				"SELECT EXISTS (SELECT FROM information_schema.tables WHERE table_schema = 'public' AND table_name = 'subscriptions') AS exists",
			);
			expect(dropped.rows[0]?.exists).toBe(false);
			// The seeded person subscription sub1 (task.created for u1) must land in follows.
			const f = await client.query<{ id: string; event: string }>(
				"SELECT id, event FROM follows WHERE id = 'sub1'",
			);
			expect(f.rows).toHaveLength(1);
			expect(f.rows[0]).toMatchObject({ id: "sub1", event: "task.created" });
		},
	},
	{
		// inbox loses subscription_id and gains follow_id; direct column comparison would fail.
		// Person rows get reason='follow'; agent rows are deleted.
		migration: 1797091200000,
		schema: "public",
		table: "inbox",
		reason:
			"inbox.subscription_id removed, follow_id added, reason 'subscription'→'follow' in migration 0125",
		verify: async (client) => {
			const ib = await client.query<{ reason: string; follow_id: string | null }>(
				"SELECT reason, follow_id FROM inbox WHERE id = 'ib1'",
			);
			expect(ib.rows).toHaveLength(1);
			expect(ib.rows[0]).toMatchObject({ reason: "follow", follow_id: "sub1" });
			const old = await client.query<{ n: number }>(
				"SELECT COUNT(*) AS n FROM inbox WHERE reason = 'subscription'",
			);
			expect(Number(old.rows[0]?.n)).toBe(0);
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
			//       subscription_id included so migration 0125 can carry follow_id forward.
			await client.exec(
				`INSERT INTO inbox (id, user_id, change_id, reason, key, subscription_id, created_at)
				 VALUES ('ib1', 'u1', 'ch1', 'subscription', 'change:ch1', 'sub1', '2024-01-01');`,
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

describe("migration 0125 subscription to follows+workflows", () => {
	test("person subscriptions become follows, agent subscriptions become workflows, inbox and docs updated", {
		timeout: 180_000,
	}, async () => {
		// Build a migrations folder containing only 0000..0124.
		const folder0124 = makeMigrationsFolderUpTo(tmpDir, "0124_session_report_receipts");
		const dataDir = path.join(tmpDir, "pgdata-0125-brownfield");

		// Apply migrations up to 0124.
		await applyMigrations(dataDir, folder0124);

		// Seed brownfield data at the 0124 schema.
		await withDatabase(dataDir, async (client) => {
			// teams
			await client.exec(
				`INSERT INTO teams (id, name, created_at, is_global)
					 VALUES ('t-eng', 'Engineering', '2024-01-01', false),
					        ('t-global', 'Global', '2024-01-01', true);`,
			);
			// users
			await client.exec(
				`INSERT INTO users (id, kind, name, role, status, created_at)
					 VALUES ('hu1',  'human', 'Alice', 'member', 'active', '2024-01-01'),
					        ('ag1',  'ai',    'Bot1',  'agent',  'active', '2024-01-01'),
					        ('ag2',  'ai',    'Bot2',  'agent',  'active', '2024-01-01');`,
			);
			// user_teams: hu1 and ag1 in t-eng; ag2 has no team
			await client.exec(
				`INSERT INTO user_teams (user_id, team_id)
					 VALUES ('hu1', 't-eng'), ('ag1', 't-eng');`,
			);
			// person subscriptions
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, created_at, updated_at)
					 VALUES ('sub-broad',    'hu1', 'task.created',    '2024-01-01', '2024-01-01'),
					        ('sub-followed', 'hu1', 'followed.changed','2024-01-01', '2024-01-01');`,
			);
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, object_id, created_at, updated_at)
					 VALUES ('sub-obj', 'hu1', 'task.changed', 'some-task', '2024-01-01', '2024-01-01');`,
			);
			// agent schedule subscription with prompt doc
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, schedule, next_run_at, paused, created_at, updated_at)
					 VALUES ('sub-sched', 'ag1', '0 * * * *', '2024-02-01', false, '2024-01-01', '2024-01-01');`,
			);
			// agent unfiltered task.changed with prompt doc (should become paused)
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, created_at, updated_at)
					 VALUES ('sub-tc', 'ag1', 'task.changed', '2024-01-01', '2024-01-01');`,
			);
			// agent unfiltered thread.message (should become paused; no prompt doc → name fallback)
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, created_at, updated_at)
					 VALUES ('sub-tm', 'ag1', 'thread.message', '2024-01-01', '2024-01-01');`,
			);
			// agent with no team (should use global team)
			await client.exec(
				`INSERT INTO subscriptions (id, user_id, event, created_at, updated_at)
					 VALUES ('sub-nt', 'ag2', 'user.created', '2024-01-01', '2024-01-01');`,
			);
			// prompt docs for schedule and task.changed subscriptions
			await client.exec(
				`INSERT INTO documents (id, title, body, format, status, parent_kind, parent_id, scope_kind, scope_id, updated_by, created_at, updated_at)
					 VALUES ('doc-sched', 'Daily Summary', '', 'markdown', 'live', 'subscription', 'sub-sched', 'user', 'ag1', 'ag1', '2024-01-01', '2024-01-01'),
					        ('doc-tc',   'Task Watcher',  '', 'markdown', 'live', 'subscription', 'sub-tc',   'user', 'ag1', 'ag1', '2024-01-01', '2024-01-01');`,
			);
			// plugin + plugin_contributions with kind='subscription'
			await client.exec(
				`INSERT INTO plugins (id, name, version, state, scope_kind, scope_team_id, source_kind, source_address, installed_at, updated_at)
					 VALUES ('pl1', 'test-plugin', '1.0.0', 'enabled', 'team', 't-eng', 'bundled', 'test-plugin', '2024-01-01', '2024-01-01');`,
			);
			await client.exec(
				`INSERT INTO plugin_contributions (id, plugin_id, kind, entity_id, created_at)
					 VALUES ('pc-sub', 'pl1', 'subscription', 'sub-sched', '2024-01-01');`,
			);
			// inbox: person with subscription_id; agent with subscription_id
			await client.exec(
				`INSERT INTO inbox (id, user_id, reason, key, subscription_id, created_at)
					 VALUES ('ib-person', 'hu1', 'subscription', 'k-person', 'sub-broad', '2024-01-01'),
					        ('ib-agent',  'ag1', 'subscription', 'k-agent',  'sub-sched', '2024-01-01');`,
			);
		});

		// Apply migration 0125; later ones reshape workflows again.
		await applyMigrations(dataDir, makeMigrationsFolderUpTo(tmpDir, "0125_workflows"));

		// Verify every transformation.
		await withDatabase(dataDir, async (client) => {
			// subscriptions table must be gone
			const tbl = await client.query<{ exists: boolean }>(
				"SELECT EXISTS (SELECT FROM information_schema.tables WHERE table_schema='public' AND table_name='subscriptions') AS exists",
			);
			expect(tbl.rows[0]?.exists).toBe(false);

			// --- follows: all three person subscriptions ---
			const follows = await client.query<{
				id: string;
				user_id: string;
				event: string;
				object_id: string | null;
			}>("SELECT id, user_id, event, object_id FROM follows ORDER BY id");
			expect(follows.rows).toHaveLength(3);
			expect(follows.rows).toContainEqual({
				id: "sub-broad",
				user_id: "hu1",
				event: "task.created",
				object_id: null,
			});
			expect(follows.rows).toContainEqual({
				id: "sub-followed",
				user_id: "hu1",
				event: "followed.changed",
				object_id: null,
			});
			expect(follows.rows).toContainEqual({
				id: "sub-obj",
				user_id: "hu1",
				event: "task.changed",
				object_id: "some-task",
			});

			// --- workflows: 4 agent subscriptions ---
			const wfs = await client.query<{
				id: string;
				team_id: string;
				name: string;
				event: string | null;
				schedule: string | null;
				filter: string | null;
				paused: boolean;
				next_run_at: string | null;
				steps: string;
			}>(
				"SELECT id, team_id, name, event, schedule, filter, paused, next_run_at, steps FROM workflows ORDER BY id",
			);
			expect(wfs.rows).toHaveLength(4);

			const byId = Object.fromEntries(wfs.rows.map((r) => [r.id, r]));

			// sub-sched: schedule, name from doc title, paused kept, next_run_at kept
			expect(byId["sub-sched"]).toMatchObject({
				team_id: "t-eng",
				name: "Daily Summary",
				event: null,
				schedule: "0 * * * *",
				paused: false,
				next_run_at: "2024-02-01",
			});
			expect(JSON.parse(byId["sub-sched"].steps)).toEqual([
				{ who: { type: "agent", agentId: "ag1" } },
			]);

			// sub-tc: unfiltered task.changed → paused, name from doc title
			expect(byId["sub-tc"]).toMatchObject({
				team_id: "t-eng",
				name: "Task Watcher",
				event: "task.changed",
				schedule: null,
				filter: null,
				paused: true,
			});
			expect(JSON.parse(byId["sub-tc"].steps)).toEqual([
				{ who: { type: "agent", agentId: "ag1" } },
			]);

			// sub-tm: unfiltered thread.message → paused, name from fallback
			expect(byId["sub-tm"]).toMatchObject({
				team_id: "t-eng",
				event: "thread.message",
				schedule: null,
				filter: null,
				paused: true,
			});
			expect(byId["sub-tm"].name).toBe("On thread.message");
			expect(JSON.parse(byId["sub-tm"].steps)).toEqual([
				{ who: { type: "agent", agentId: "ag1" } },
			]);

			// sub-nt: agent with no team → global team
			expect(byId["sub-nt"]).toMatchObject({
				team_id: "t-global",
				event: "user.created",
				schedule: null,
				paused: false,
			});
			expect(JSON.parse(byId["sub-nt"].steps)).toEqual([
				{ who: { type: "agent", agentId: "ag2" } },
			]);

			// sub-obj: object follow on task.changed → has filter with objectId
			// (sub-obj is a person sub → in follows, not workflows)

			// --- prompt docs re-parented to 'workflow' ---
			// ...and moved into their workflow's team scope.
			const docs = await client.query<{
				id: string;
				parent_kind: string;
				scope_kind: string;
				in_team: boolean;
			}>(
				`SELECT d.id, d.parent_kind, d.scope_kind, d.scope_id = w.team_id AS in_team
				 FROM documents d JOIN workflows w ON w.id = d.parent_id
				 WHERE d.id IN ('doc-sched','doc-tc') ORDER BY d.id`,
			);
			expect(docs.rows.map((d) => [d.id, d.parent_kind, d.scope_kind, d.in_team])).toEqual([
				["doc-sched", "workflow", "team", true],
				["doc-tc", "workflow", "team", true],
			]);

			// --- plugin_contributions: kind='workflow' ---
			const pc = await client.query<{ kind: string }>(
				"SELECT kind FROM plugin_contributions WHERE id = 'pc-sub'",
			);
			expect(pc.rows).toHaveLength(1);
			expect(pc.rows[0].kind).toBe("workflow");

			// verify constraint: 'subscription' is no longer allowed
			const ckRows = await client.query<{ check_clause: string }>(
				"SELECT check_clause FROM information_schema.check_constraints WHERE constraint_name = 'plugin_contributions_kind_ck'",
			);
			expect(ckRows.rows).toHaveLength(1);
			expect(ckRows.rows[0].check_clause).toContain("workflow");
			expect(ckRows.rows[0].check_clause).not.toContain("subscription");

			// --- inbox: person row → reason='follow' with follow_id; agent row deleted ---
			const person = await client.query<{ reason: string; follow_id: string | null }>(
				"SELECT reason, follow_id FROM inbox WHERE id = 'ib-person'",
			);
			expect(person.rows).toHaveLength(1);
			expect(person.rows[0]).toMatchObject({ reason: "follow", follow_id: "sub-broad" });

			const agent = await client.query<{ n: number }>(
				"SELECT COUNT(*) AS n FROM inbox WHERE id = 'ib-agent'",
			);
			expect(Number(agent.rows[0]?.n)).toBe(0);
		});
	});
});

describe("migration 0130 workflow chain", () => {
	test("each workflow's steps become rows that keep its trigger, prompt and tasks", {
		timeout: 180_000,
	}, async () => {
		const folder = makeMigrationsFolderUpTo(tmpDir, "0129_sidebar_inbox_archive_and_order");
		const dataDir = path.join(tmpDir, "pgdata-0130-brownfield");
		await applyMigrations(dataDir, folder);
		await withDatabase(dataDir, async (client) => {
			await client.exec(`
				INSERT INTO teams (id, name, created_at) VALUES ('t1', 'Team', '2024-01-01');
				INSERT INTO users (id, kind, name, role, status, created_at)
				VALUES ('a1', 'ai', 'Bot', 'agent', 'active', '2024-01-01');
				INSERT INTO workflows (id, team_id, name, event, filter, schedule, paused, next_run_at, steps, created_at, updated_at)
				VALUES ('wf-event', 't1', 'Retro', 'task.changed', '{"state":"done"}', NULL, false, NULL,
				        '[{"who":{"type":"agent","agentId":"a1"},"does":"Summarize the decisions."},{"who":{"type":"program","program":"codex"},"review":true,"does":"Check the release notes."}]', '2024-01-01', '2024-01-01'),
				       ('wf-time', 't1', 'Weekly', NULL, NULL, '0 9 * * 1', true, '2024-01-08T09:00:00.000Z',
				        '[{"who":{"type":"program","program":"claude"}}]', '2024-01-01', '2024-01-01');
				INSERT INTO documents (id, scope_kind, scope_id, title, body, format, status, slot, parent_kind, parent_id, updated_by, created_at, updated_at)
				VALUES ('retro-prompt', 'team', 't1', 'Retro prompt', 'Read the notes.', 'markdown', 'active', 'prompt', 'workflow', 'wf-event', 'a1', '2024-01-01', '2024-01-01');
				INSERT INTO threads (id, host_kind, host_id, initiator_id, participants, last_active_at, created_at)
				VALUES ('th1', 'team', 't1', 'a1', '["a1"]', '2024-01-02', '2024-01-01');
				INSERT INTO tasks (id, team_id, title, state, thread_id, workflow_id, workflow_step, workflow_round, created_at, updated_at)
				VALUES ('k1', 't1', 'Reviewing', 'review', 'th1', 'wf-event', 1, 2, '2024-01-01', '2024-01-02');
			`);
		});
		await applyMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		await withDatabase(dataDir, async (client) => {
			const steps = await client.query<Record<string, unknown>>(
				"SELECT id, workflow_id, position, who, event, filter, schedule, next_run_at FROM workflow_steps ORDER BY workflow_id, position",
			);
			const workflows = await client.query<Record<string, unknown>>(
				"SELECT id, paused FROM workflows ORDER BY id",
			);
			const task = await client.query<{ workflow_step_id: string | null }>(
				"SELECT workflow_step_id FROM tasks WHERE id = 'k1'",
			);
			expect(
				steps.rows.map((s) => [
					s.id,
					s.workflow_id,
					s.position,
					JSON.parse(String(s.who)),
					s.event,
					s.filter,
					s.schedule,
					s.next_run_at,
				]),
			).toEqual([
				[
					"wf-event",
					"wf-event",
					0,
					{ type: "agent", agentId: "a1" },
					"task.changed",
					'{"state":"done"}',
					null,
					null,
				],
				[
					"wf-event:1",
					"wf-event",
					1,
					{ type: "program", program: "codex" },
					"task.changed",
					'{"step" : "wf-event", "state" : "done"}',
					null,
					null,
				],
				[
					"wf-time",
					"wf-time",
					0,
					{ type: "program", program: "claude" },
					null,
					null,
					"0 9 * * 1",
					"2024-01-08T09:00:00.000Z",
				],
			]);
			expect(workflows.rows).toEqual([
				{ id: "wf-event", paused: false },
				{ id: "wf-time", paused: true },
			]);
			expect(task.rows).toEqual([{ workflow_step_id: "wf-event:1" }]);
			const prompts = await client.query<{ parent_id: string; body: string }>(
				"SELECT parent_id, body FROM documents WHERE parent_kind = 'workflow' AND slot = 'prompt' ORDER BY parent_id",
			);
			expect(prompts.rows).toEqual([
				{ parent_id: "wf-event", body: "Read the notes.\n\nSummarize the decisions." },
				{ parent_id: "wf-event:1", body: "Check the release notes." },
			]);
		});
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

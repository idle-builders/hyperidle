import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { PGlite } from "@electric-sql/pglite";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { applyRunnerMigrations } from "../migrate.js";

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

const REAL_MIGRATIONS_FOLDER = path.resolve(__dirname, "../../drizzle");
const JOURNAL_PATH = "meta/_journal.json";

const DRIZZLE_FOLDER = fileURLToPath(new URL("../../drizzle/", import.meta.url));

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

async function withDb<T>(dataDir: string, run: (client: PGlite) => Promise<T>): Promise<T> {
	const client = new PGlite(dataDir);
	await client.waitReady;
	try {
		return await run(client);
	} finally {
		await client.close();
	}
}

let tmpDir: string;

beforeEach(() => {
	tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-runner-db-migrate-test-"));
});

afterEach(() => {
	fs.rmSync(tmpDir, { recursive: true, force: true });
});

describe("applyRunnerMigrations", () => {
	test("runs migrations on a fresh database and returns applied > 0", {
		timeout: 15_000,
	}, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		const result = await applyRunnerMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(result.applied).toBeGreaterThan(0);
		expect(result.schemaVersion).toBeGreaterThan(0);
	});

	test("is idempotent: re-run returns same schemaVersion", { timeout: 15_000 }, async () => {
		const dataDir = path.join(tmpDir, "pgdata");
		const first = await applyRunnerMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		const second = await applyRunnerMigrations(dataDir, REAL_MIGRATIONS_FOLDER);
		expect(second.schemaVersion).toBe(first.schemaVersion);
	});
});

describe("migration 0006 drop subscription requests", () => {
	test("every subscription request is deleted, whatever its status; other source kinds are kept", {
		timeout: 15_000,
	}, async () => {
		const folder0005 = makeMigrationsFolderUpTo(tmpDir, "0005_runner_report_delivery");
		const dataDir = path.join(tmpDir, "pgdata-0006-brownfield");

		await applyRunnerMigrations(dataDir, folder0005);

		await withDb(dataDir, async (client) => {
			await client.exec(
				`INSERT INTO agent_session_requests
					   (id, source_kind, source_id, stream_id, agent_id, prompt_mode, source_correlation_json,
					    idempotency_key, status, created_at, updated_at)
					 VALUES
					   ('req-sub-pending',  'subscription', 'sub1', 'st1', 'ag1', 'default', '{}', 'ik1', 'pending',   '2024-01-01', '2024-01-01'),
					   ('req-sub-done',     'subscription', 'sub2', 'st2', 'ag1', 'default', '{}', 'ik2', 'completed', '2024-01-01', '2024-01-01'),
					   ('req-task-pending', 'task',         'tk1',  'st3', 'ag1', 'default', '{}', 'ik3', 'pending',   '2024-01-01', '2024-01-01');`,
			);
			await client.exec(
				`INSERT INTO agent_session_requests
					   (id, source_kind, source_id, stream_id, agent_id, prompt_mode, source_correlation_json,
					    idempotency_key, status, claim_token, claim_expires_at, created_at, updated_at)
					 VALUES
					   ('req-sub-claimed', 'subscription', 'sub3', 'st4', 'ag1', 'default', '{}', 'ik4', 'claimed', 'tok', '2024-01-01', '2024-01-01', '2024-01-01');`,
			);
		});

		await applyRunnerMigrations(dataDir, REAL_MIGRATIONS_FOLDER);

		await withDb(dataDir, async (client) => {
			const rows = await client.query<{ id: string }>(
				"SELECT id FROM agent_session_requests ORDER BY id",
			);
			expect(rows.rows.map((r) => r.id)).toEqual(["req-task-pending"]);
		});
	});
});

import * as fsPromises from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	backupDataDir,
	latestBackupPath,
	listBackups,
	pruneBackupsTiered,
	pruneStaleStaging,
	startDatabaseBackups,
} from "../src/backup.js";
import { createPgliteDb } from "../src/connection.js";

let tmpDir: string;
let dbPath: string;

beforeEach(async () => {
	tmpDir = await fsPromises.mkdtemp(path.join(os.tmpdir(), "backup-test-"));
	dbPath = path.join(tmpDir, "hyperidle-pg");
	// Create a minimal database directory with one file so the copy is not empty.
	await fsPromises.mkdir(dbPath, { recursive: true });
	await fsPromises.writeFile(path.join(dbPath, "data.db"), "db-content");
});

afterEach(async () => {
	await fsPromises.rm(tmpDir, { recursive: true, force: true });
	vi.useRealTimers();
});

// ---------------------------------------------------------------------------

describe("backupDataDir", () => {
	it("creates a backup directory that is a sibling of the database", async () => {
		const backupPath = await backupDataDir(dbPath);

		expect(path.dirname(backupPath)).toBe(tmpDir);
		expect(path.basename(backupPath)).toMatch(/^hyperidle-pg-backup-/);
	});

	it("backup directory contains the same files as the original", async () => {
		const backupPath = await backupDataDir(dbPath);

		const entries = await fsPromises.readdir(backupPath);
		expect(entries).toContain("data.db");
	});

	it("original database directory still exists after backup", async () => {
		await backupDataDir(dbPath);

		const stat = await fsPromises.stat(dbPath);
		expect(stat.isDirectory()).toBe(true);
	});
});

// ---------------------------------------------------------------------------

describe("listBackups", () => {
	it("returns an empty array when no backups exist", async () => {
		const backups = await listBackups(dbPath);
		expect(backups).toEqual([]);
	});

	it("returns backups sorted oldest-first", async () => {
		// Create two backups with a small time gap to get different timestamps.
		const first = await backupDataDir(dbPath);
		// Bump the clock so the timestamp differs.
		await new Promise<void>((resolve) => setTimeout(resolve, 10));
		const second = await backupDataDir(dbPath);

		const backups = await listBackups(dbPath);
		expect(backups[0]).toBe(first);
		expect(backups[1]).toBe(second);
	});
});

// ---------------------------------------------------------------------------

describe("latestBackupPath", () => {
	it("returns null when no backups exist", async () => {
		const result = await latestBackupPath(dbPath);
		expect(result).toBeNull();
	});

	it("returns the most recent backup", async () => {
		await backupDataDir(dbPath);
		await new Promise<void>((resolve) => setTimeout(resolve, 10));
		const second = await backupDataDir(dbPath);

		const result = await latestBackupPath(dbPath);
		expect(result).toBe(second);
	});
});

// ---------------------------------------------------------------------------

async function makeBackupAt(iso: string, hidden = false): Promise<string> {
	const stamp = new Date(iso).toISOString().replace(/[-:.Z]/g, "");
	const name = `${hidden ? "." : ""}${path.basename(dbPath)}-backup-${stamp}-aaaaaa`;
	const backupPath = path.join(tmpDir, name);
	await fsPromises.mkdir(backupPath);
	return backupPath;
}

describe("pruneBackupsTiered", () => {
	it("keeps the latest three copies and the newest copy on each of seven UTC dates", async () => {
		vi.setSystemTime(new Date("2026-01-05T04:00:00Z"));
		await makeBackupAt("2025-12-29T23:59:59.999Z");
		const oldestDaily = await makeBackupAt("2025-12-30T00:00:00Z");
		await makeBackupAt("2026-01-04T01:00:00Z");
		const yesterday = await makeBackupAt("2026-01-04T23:59:59.999Z");
		await makeBackupAt("2026-01-05T00:00:00Z");
		const hourly = await Promise.all([
			makeBackupAt("2026-01-05T01:00:00Z"),
			makeBackupAt("2026-01-05T02:00:00Z"),
			makeBackupAt("2026-01-05T03:00:00Z"),
		]);

		await pruneBackupsTiered(dbPath);

		expect(await listBackups(dbPath)).toEqual([oldestDaily, yesterday, ...hourly]);
	});

	it("keeps only the latest three copies if all backup dates are ahead of the clock", async () => {
		vi.setSystemTime(new Date("2026-01-05T23:59:59.999Z"));
		await makeBackupAt("2026-01-06T00:00:00Z");
		const hourly = await Promise.all([
			makeBackupAt("2026-01-07T00:00:00Z"),
			makeBackupAt("2026-01-08T00:00:00Z"),
			makeBackupAt("2026-01-09T00:00:00Z"),
		]);

		await pruneBackupsTiered(dbPath);

		expect(await listBackups(dbPath)).toEqual(hourly);
	});
});

// ---------------------------------------------------------------------------

describe("pruneStaleStaging", () => {
	it("removes partial copies while preserving finished backups and unrelated hidden folders", async () => {
		const backup = await makeBackupAt("2026-01-05T01:00:00Z");
		const staging = await makeBackupAt("2026-01-05T02:00:00Z", true);
		await fsPromises.mkdir(path.join(staging, "data"));
		const unrelated = path.join(tmpDir, `.${path.basename(dbPath)}-backup-notes`);
		await fsPromises.mkdir(unrelated);

		await pruneStaleStaging(dbPath);

		await expect(fsPromises.stat(staging)).rejects.toMatchObject({ code: "ENOENT" });
		expect(await listBackups(dbPath)).toEqual([backup]);
		expect((await fsPromises.stat(unrelated)).isDirectory()).toBe(true);
	});
});

// ---------------------------------------------------------------------------

describe("startDatabaseBackups", () => {
	it("writes a new backup every hour while the same server is running", async () => {
		vi.useFakeTimers();
		const hour = 60 * 60 * 1000;
		const startedAt = Date.now();
		const runExclusive = <T>(fn: () => Promise<T>): Promise<T> => fn();
		const onError = vi.fn();
		const stop = startDatabaseBackups(dbPath, runExclusive, onError);
		try {
			await vi.waitFor(async () => expect(await listBackups(dbPath)).toHaveLength(1));
			await vi.advanceTimersByTimeAsync(startedAt + hour - Date.now());
			await vi.waitFor(async () => expect(await listBackups(dbPath)).toHaveLength(2));
			await vi.advanceTimersByTimeAsync(startedAt + 2 * hour - Date.now());
			await vi.waitFor(async () => expect(await listBackups(dbPath)).toHaveLength(3));
			expect(onError).not.toHaveBeenCalled();
		} finally {
			await stop();
		}
	});

	it("restores the committed rows when the backup source is a symlink", async () => {
		const livePath = path.join(tmpDir, "live-db");
		const linkPath = path.join(tmpDir, "db-link");
		await fsPromises.symlink(livePath, linkPath, "dir");
		const live = await createPgliteDb(livePath);
		try {
			await live.db.execute(sql`CREATE TABLE restore_probe (id integer PRIMARY KEY)`);
			await live.db.execute(sql`INSERT INTO restore_probe VALUES (1)`);
			const onError = vi.fn();
			await startDatabaseBackups(linkPath, live.runExclusive, onError)();
			expect(onError).not.toHaveBeenCalled();
			await live.db.execute(sql`INSERT INTO restore_probe VALUES (2)`);
			const restoredPath = path.join(tmpDir, "restored");
			const [backup] = await listBackups(linkPath);
			await fsPromises.cp(backup, restoredPath, { recursive: true });
			const restored = await createPgliteDb(restoredPath);
			try {
				const { rows } = await restored.db.execute(sql`SELECT id FROM restore_probe ORDER BY id`);
				expect(rows).toEqual([{ id: 1 }]);
			} finally {
				await restored.close();
			}
		} finally {
			await live.close();
		}
	});

	it("waits only the remaining time after a restart", async () => {
		vi.useFakeTimers();
		const first = await backupDataDir(dbPath);
		const halfHour = 30 * 60 * 1000;
		vi.setSystemTime(Date.now() + halfHour);
		const runExclusive = <T>(fn: () => Promise<T>): Promise<T> => fn();
		const stop = startDatabaseBackups(dbPath, runExclusive, vi.fn());
		try {
			await vi.waitFor(() => expect(vi.getTimerCount()).toBe(1));
			expect(await listBackups(dbPath)).toEqual([first]);
			await vi.advanceTimersByTimeAsync(halfHour);
			await vi.waitFor(async () => expect(await listBackups(dbPath)).toHaveLength(2));
		} finally {
			await stop();
		}
	});

	it("skips in-memory databases without taking the lock", async () => {
		const runExclusive = vi.fn(<T>(fn: () => Promise<T>): Promise<T> => fn());
		await startDatabaseBackups(":memory:", runExclusive, vi.fn())();
		expect(runExclusive).not.toHaveBeenCalled();
	});
});

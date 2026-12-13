import * as fsPromises from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	backupDataDir,
	latestBackupPath,
	listBackups,
	pruneBackups,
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

describe("pruneBackups", () => {
	it("does nothing when fewer backups than the keep count exist", async () => {
		await backupDataDir(dbPath);
		await pruneBackups(dbPath, 3);

		const backups = await listBackups(dbPath);
		expect(backups).toHaveLength(1);
	});

	it("removes old backups keeping only the newest N", async () => {
		// Create 5 backups
		const created: string[] = [];
		for (let i = 0; i < 5; i++) {
			created.push(await backupDataDir(dbPath));
			await new Promise<void>((resolve) => setTimeout(resolve, 10));
		}

		await pruneBackups(dbPath, 3);

		const remaining = await listBackups(dbPath);
		expect(remaining).toHaveLength(3);
		// The oldest two should be gone, newest three kept
		expect(remaining).toContain(created[2]);
		expect(remaining).toContain(created[3]);
		expect(remaining).toContain(created[4]);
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

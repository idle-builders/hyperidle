import * as fsPromises from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	backupDataDir,
	latestBackupPath,
	listBackups,
	pruneBackups,
	runDailyBackupIfNeeded,
	startDatabaseBackups,
} from "../src/backup.js";

// vi.mock is hoisted — no outer-variable references allowed inside the factory
vi.mock("electron", () => ({
	app: { isPackaged: false },
}));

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

describe("runDailyBackupIfNeeded", () => {
	it("creates a backup when no previous backup exists", async () => {
		const result = await runDailyBackupIfNeeded(dbPath, 3);

		expect(result).not.toBeNull();
		const backups = await listBackups(dbPath);
		expect(backups).toHaveLength(1);
	});

	it("creates a backup when the last backup is older than 24 hours", async () => {
		// Make a first backup then advance the system clock by >24h.
		await backupDataDir(dbPath);

		vi.useFakeTimers();
		vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);

		await runDailyBackupIfNeeded(dbPath, 3);

		// A new backup should now be the latest alongside the original.
		const backups = await listBackups(dbPath);
		expect(backups.length).toBeGreaterThanOrEqual(2);
	});

	it("skips backup when a backup was made within the last 24 hours", async () => {
		await backupDataDir(dbPath);

		const result = await runDailyBackupIfNeeded(dbPath, 3);
		expect(result).toBeNull();
	});

	it("returns null when the database directory does not exist", async () => {
		const missingDb = path.join(tmpDir, "no-such-db");
		const result = await runDailyBackupIfNeeded(missingDb, 3);
		expect(result).toBeNull();
	});

	it("prunes old backups after creating a new one", async () => {
		// Pre-create 3 backups
		for (let i = 0; i < 3; i++) {
			await backupDataDir(dbPath);
			await new Promise<void>((resolve) => setTimeout(resolve, 10));
		}

		vi.useFakeTimers();
		vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);

		await runDailyBackupIfNeeded(dbPath, 3);

		const remaining = await listBackups(dbPath);
		expect(remaining).toHaveLength(3);
	});
});

describe("startDatabaseBackups", () => {
	it("creates a backup on startup and fires again when 24 hours have passed", async () => {
		// runExclusive forwards directly to the function — no actual DB lock needed
		const runExclusive = <T>(fn: () => Promise<T>): Promise<T> => fn();
		const onError = vi.fn();

		// Let the initial backup run with real async (no fake timers yet).
		const stop = startDatabaseBackups(dbPath, runExclusive, onError);
		// Stop immediately so the interval does not fire during the await.
		await stop();

		const first = await latestBackupPath(dbPath);
		expect(first).toMatch(/hyperidle-pg-backup-/);

		// Advance past the 24-hour window and trigger a second scheduled backup.
		vi.useFakeTimers();
		vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
		const stop2 = startDatabaseBackups(dbPath, runExclusive, onError);
		await stop2();

		const backups = await listBackups(dbPath);
		expect(backups.length).toBeGreaterThanOrEqual(2);
		expect(onError).not.toHaveBeenCalled();
	});
});

/**
 * runMigrations() calls applyMigrations from @hyperidle/db and throws when isDowngrade() returns
 * true; resolveMigrationsFolder() returns a path ending with drizzle, resolving to
 * process.resourcesPath/drizzle in a packaged app. The mock surface here is derived from the real
 * `@hyperidle/db` barrel (`applyMigrations`/`isDowngrade`/`getPendingCount` only), so it cannot
 * invent a symbol the barrel does not export.
 */

import * as nodeFsPromises from "node:fs/promises";
import * as nodeOs from "node:os";
import * as nodePath from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	backupDataDir,
	prepareBackupIfNeeded,
	resolveMigrationsFolder,
	runMigrations,
} from "../src/migrate.js";

// ---------------------------------------------------------------------------
// Mock electron — app.isPackaged defaults to false (dev mode). The packaged-app
// tests below override isPackaged per-test via vi.doMock().
// ---------------------------------------------------------------------------
vi.mock("electron", () => ({
	app: {
		isPackaged: false,
	},
}));

// ---------------------------------------------------------------------------
// Mock @hyperidle/db — applyMigrations, isDowngrade, getPendingCount live there
// ---------------------------------------------------------------------------
vi.mock("@hyperidle/db", async (importOriginal) => {
	const original = await importOriginal<typeof import("@hyperidle/db")>();
	return {
		...original,
		applyMigrations: vi.fn(async () => ({ applied: 2, schemaVersion: 2 })),
		isDowngrade: vi.fn(async () => false),
		getPendingCount: vi.fn(async () => 0),
	};
});

describe("resolveMigrationsFolder", () => {
	it("returns a path that ends with drizzle", () => {
		const folder = resolveMigrationsFolder();
		expect(folder).toMatch(/drizzle$/);
	});

	it("returns an absolute path", () => {
		const folder = resolveMigrationsFolder();
		expect(folder.startsWith("/")).toBe(true);
	});
});

describe("runMigrations", () => {
	it("calls applyMigrations with the provided dbPath and migrationsFolder", async () => {
		const { applyMigrations } = await import("@hyperidle/db");
		const applyMock = applyMigrations as ReturnType<typeof vi.fn>;
		applyMock.mockClear();

		await runMigrations("/tmp/test.db", "/tmp/drizzle");
		expect(applyMock).toHaveBeenCalledWith("/tmp/test.db", "/tmp/drizzle");
	});

	it("returns a MigrationOrchestrationResult with applied count", async () => {
		const { applyMigrations } = await import("@hyperidle/db");
		(applyMigrations as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
			applied: 5,
			schemaVersion: 5,
		});

		const result = await runMigrations("/tmp/test.db", "/tmp/drizzle");
		expect(result.applied).toBe(5);
		expect(result.schemaVersion).toBe(5);
	});

	it("throws when isDowngrade() returns true (schema newer than app)", async () => {
		const { isDowngrade } = await import("@hyperidle/db");
		(isDowngrade as ReturnType<typeof vi.fn>).mockResolvedValueOnce(true);

		await expect(runMigrations("/tmp/test.db", "/tmp/drizzle")).rejects.toThrow(/downgrade/i);
	});

	it("does not call applyMigrations when downgrade is detected", async () => {
		const { isDowngrade, applyMigrations } = await import("@hyperidle/db");
		(isDowngrade as ReturnType<typeof vi.fn>).mockResolvedValueOnce(true);
		const applyMock = applyMigrations as ReturnType<typeof vi.fn>;
		applyMock.mockClear();

		try {
			await runMigrations("/tmp/test.db", "/tmp/drizzle");
		} catch {
			// expected
		}
		expect(applyMock).not.toHaveBeenCalled();
	});

	it("propagates errors from applyMigrations", async () => {
		const { applyMigrations, isDowngrade } = await import("@hyperidle/db");
		(isDowngrade as ReturnType<typeof vi.fn>).mockResolvedValueOnce(false);
		(applyMigrations as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error("SQLITE_IOERR"));

		await expect(runMigrations("/tmp/test.db", "/tmp/drizzle")).rejects.toThrow("SQLITE_IOERR");
	});
});

// ---------------------------------------------------------------------------
// Production path resolution (app.isPackaged branch)
// ---------------------------------------------------------------------------
// @lore: vi.mock — hoisted above imports; use vi.doMock() + vi.resetModules() for per-test module control

describe("resolveMigrationsFolder — packaged app", () => {
	it("returns process.resourcesPath/drizzle when app.isPackaged is true", async () => {
		// Set up process.resourcesPath before the module loads
		Object.defineProperty(process, "resourcesPath", {
			value: "/tmp/test-resources",
			configurable: true,
			writable: true,
		});

		// vi.doMock is NOT hoisted — it applies to the NEXT dynamic import
		vi.doMock("electron", () => ({
			app: { isPackaged: true },
		}));

		// Reset module registry so the next import() gets a fresh module
		// that picks up the vi.doMock above
		vi.resetModules();

		const { resolveMigrationsFolder: resolvePackaged } = await import("../src/migrate.js");
		const folder = resolvePackaged();
		expect(folder).toBe("/tmp/test-resources/drizzle");

		// Restore
		vi.doUnmock("electron");
		vi.resetModules();
	});

	it("returns monorepo db/drizzle path in dev mode (app.isPackaged is false)", async () => {
		vi.doMock("electron", () => ({
			app: { isPackaged: false },
		}));

		vi.resetModules();
		const { resolveMigrationsFolder: resolveDev } = await import("../src/migrate.js");

		const folder = resolveDev();
		expect(folder).toMatch(/drizzle$/);
		expect(folder.startsWith("/")).toBe(true);

		vi.doUnmock("electron");
		vi.resetModules();
	});
});

// ---------------------------------------------------------------------------
// Backup helpers — real filesystem, temp dirs
// ---------------------------------------------------------------------------

describe("backupDataDir", () => {
	let tmpDir = "";
	beforeEach(async () => {
		tmpDir = await nodeFsPromises.mkdtemp(nodePath.join(nodeOs.tmpdir(), "hi-backup-test-"));
	});
	afterEach(async () => {
		await nodeFsPromises.rm(tmpDir, { recursive: true, force: true });
	});

	it("creates a dated backup sibling and copies all contents", async () => {
		const dataDir = nodePath.join(tmpDir, "hyperidle-pg");
		await nodeFsPromises.mkdir(dataDir);
		await nodeFsPromises.writeFile(nodePath.join(dataDir, "data.bin"), "original");

		const backupPath = await backupDataDir(dataDir);

		const backupContent = await nodeFsPromises.readFile(
			nodePath.join(backupPath, "data.bin"),
			"utf-8",
		);
		expect(backupContent).toBe("original");
	});

	it("names the backup after the data dir basename with a timestamp suffix", async () => {
		const dataDir = nodePath.join(tmpDir, "hyperidle-pg");
		await nodeFsPromises.mkdir(dataDir);

		const backupPath = await backupDataDir(dataDir);

		expect(nodePath.basename(backupPath)).toMatch(
			/^hyperidle-pg-backup-\d{8}T\d{9}-[a-zA-Z0-9]{6}$/,
		);
	});

	it("places the backup next to the data dir", async () => {
		const dataDir = nodePath.join(tmpDir, "hyperidle-pg");
		await nodeFsPromises.mkdir(dataDir);

		const backupPath = await backupDataDir(dataDir);

		expect(nodePath.dirname(backupPath)).toBe(tmpDir);
	});
});

describe("prepareBackupIfNeeded", () => {
	let tmpDir = "";
	beforeEach(async () => {
		tmpDir = await nodeFsPromises.mkdtemp(nodePath.join(nodeOs.tmpdir(), "hi-prepare-test-"));
	});
	afterEach(async () => {
		await nodeFsPromises.rm(tmpDir, { recursive: true, force: true });
	});

	it("backs up pending migrations and retains the three newest automatic backups", async () => {
		const { getPendingCount } = await import("@hyperidle/db");
		(getPendingCount as ReturnType<typeof vi.fn>).mockResolvedValueOnce(2);

		const dataDir = nodePath.join(tmpDir, "hyperidle-pg");
		await nodeFsPromises.mkdir(dataDir);
		await nodeFsPromises.writeFile(nodePath.join(dataDir, "data.bin"), "original");
		for (let i = 1; i <= 3; i++) {
			await nodeFsPromises.mkdir(
				nodePath.join(tmpDir, `hyperidle-pg-backup-2026010${i}T000000000-aaaaaa`),
			);
		}
		const manual = "hyperidle-pg-backup-20250101T000000000-manual-copy";
		await nodeFsPromises.mkdir(nodePath.join(tmpDir, manual));

		const backupPath = await prepareBackupIfNeeded(dataDir, "/tmp/drizzle");

		expect(typeof backupPath).toBe("string");
		await expect(
			nodeFsPromises.readFile(nodePath.join(backupPath ?? "", "data.bin"), "utf-8"),
		).resolves.toBe("original");
		expect((await nodeFsPromises.readdir(tmpDir)).sort()).toEqual([
			"hyperidle-pg",
			manual,
			"hyperidle-pg-backup-20260102T000000000-aaaaaa",
			"hyperidle-pg-backup-20260103T000000000-aaaaaa",
			nodePath.basename(backupPath ?? ""),
		]);
	});

	it("returns null when nothing is pending", async () => {
		const { getPendingCount } = await import("@hyperidle/db");
		(getPendingCount as ReturnType<typeof vi.fn>).mockResolvedValueOnce(0);

		const dataDir = nodePath.join(tmpDir, "hyperidle-pg");
		await nodeFsPromises.mkdir(dataDir);

		const backupPath = await prepareBackupIfNeeded(dataDir, "/tmp/drizzle");

		expect(backupPath).toBeNull();
		expect(await nodeFsPromises.readdir(tmpDir)).toEqual(["hyperidle-pg"]);
	});

	it("returns null when data dir does not exist (fresh install)", async () => {
		const { getPendingCount } = await import("@hyperidle/db");
		(getPendingCount as ReturnType<typeof vi.fn>).mockResolvedValueOnce(5);

		const dataDir = nodePath.join(tmpDir, "hyperidle-pg-nonexistent");

		const backupPath = await prepareBackupIfNeeded(dataDir, "/tmp/drizzle");

		expect(backupPath).toBeNull();
	});
});

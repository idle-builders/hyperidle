import * as fs from "node:fs";
import * as fsPromises from "node:fs/promises";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { applyMigrations, getPendingCount, isDowngrade } from "@hyperidle/db";
import { app } from "electron";

export interface MigrationOrchestrationResult {
	applied: number;
	schemaVersion: number;
}

const BACKUP_KEEP = 3;

/** Copies the data directory to a dated sibling and returns the backup path. */
export async function backupDataDir(dbPath: string): Promise<string> {
	const parent = path.dirname(dbPath);
	const prefix = `${path.basename(dbPath)}-backup-`;
	const stamp = new Date().toISOString().replace(/[-:.Z]/g, "");
	const stagingPrefix = path.join(parent, `.${prefix}${stamp}-`);
	const stagingDir = await fsPromises.mkdtemp(stagingPrefix);
	const backupPath = path.join(parent, path.basename(stagingDir).slice(1));
	const copy = path.join(stagingDir, "data");
	try {
		await fsPromises.cp(dbPath, copy, { recursive: true });
		await fsPromises.rename(copy, backupPath);
		return backupPath;
	} finally {
		await fsPromises.rm(stagingDir, { recursive: true, force: true });
	}
}

async function listBackups(dbPath: string): Promise<string[]> {
	const parent = path.dirname(dbPath);
	const prefix = `${path.basename(dbPath)}-backup-`;
	const entries = await fsPromises.readdir(parent, { withFileTypes: true });
	return entries
		.filter(
			(entry) =>
				entry.isDirectory() &&
				entry.name.startsWith(prefix) &&
				/^\d{8}T\d{9}-[a-zA-Z0-9]{6}$/.test(entry.name.slice(prefix.length)),
		)
		.map(({ name }) => name)
		.sort()
		.map((name) => path.join(parent, name));
}

export async function latestBackupPath(dbPath: string): Promise<string | null> {
	return (await listBackups(dbPath)).at(-1) ?? null;
}

/**
 * Creates a backup of the data directory before migrations if there are pending migrations.
 * Returns the backup path, or null when no backup was needed.
 */
export async function prepareBackupIfNeeded(
	dbPath: string,
	migrationsFolder: string,
): Promise<string | null> {
	if (!fs.existsSync(dbPath)) {
		return null;
	}
	const pending = await getPendingCount(dbPath, migrationsFolder);
	if (pending === 0) {
		return null;
	}
	const backupPath = await backupDataDir(dbPath);
	const olderBackups = (await listBackups(dbPath)).filter((backup) => backup !== backupPath);
	const toRemove = olderBackups.slice(0, Math.max(0, olderBackups.length - (BACKUP_KEEP - 1)));
	await Promise.all(
		toRemove.map((backup) => fsPromises.rm(backup, { recursive: true, force: true })),
	);
	return backupPath;
}

// @lore: packaged app — import.meta.url → dist/main.cjs (esbuild CJS shim); migrations at process.resourcesPath/drizzle via electron-builder extraResources
export function resolveMigrationsFolder(): string {
	if (app.isPackaged) {
		return path.join(process.resourcesPath, "drizzle");
	}
	const currentDir =
		typeof __dirname === "string" ? __dirname : path.dirname(fileURLToPath(import.meta.url));
	return path.resolve(currentDir, "..", "..", "..", "framework", "db", "drizzle");
}

/** Does NOT seed — desktop starts with empty database. */
export async function runMigrations(
	dbPath: string,
	migrationsFolder: string,
): Promise<MigrationOrchestrationResult> {
	if (await isDowngrade(dbPath, migrationsFolder)) {
		throw new Error(
			`Schema downgrade detected: the database at ${dbPath} was created by a newer version of the app. ` +
				"Please update the application or restore from a backup.",
		);
	}

	const result = await applyMigrations(dbPath, migrationsFolder);
	return { applied: result.applied, schemaVersion: result.schemaVersion };
}

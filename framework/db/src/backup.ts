import * as fs from "node:fs";
import * as fsPromises from "node:fs/promises";
import * as path from "node:path";

const BACKUP_KEEP = 3;
const HOUR_MS = 60 * 60 * 1000;
const BACKUP_INTERVAL_MS = 24 * HOUR_MS;

/**
 * Copies the PGlite data directory to a dated sibling and returns the new path.
 * Uses an atomic rename so an interrupted backup never leaves a partial copy.
 */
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
		await fsPromises.rm(path.join(copy, "postmaster.pid"), { force: true });
		await fsPromises.rename(copy, backupPath);
		return backupPath;
	} finally {
		await fsPromises.rm(stagingDir, { recursive: true, force: true });
	}
}

// @lore: backup name ends with 8-digit date + T + 9-digit time + "-" + 6-char mkdtemp random; lexicographic sort equals chronological sort
const BACKUP_NAME_RE = /^\d{8}T\d{9}-[a-zA-Z0-9]{6}$/;

/** Returns backup paths for dbPath sorted oldest-first. */
export async function listBackups(dbPath: string): Promise<string[]> {
	const parent = path.dirname(dbPath);
	const prefix = `${path.basename(dbPath)}-backup-`;
	let entries: { isDirectory(): boolean; name: string }[];
	try {
		entries = await fsPromises.readdir(parent, { withFileTypes: true, encoding: "utf-8" });
	} catch {
		return [];
	}
	return entries
		.filter(
			(entry) =>
				entry.isDirectory() &&
				entry.name.startsWith(prefix) &&
				BACKUP_NAME_RE.test(entry.name.slice(prefix.length)),
		)
		.map(({ name }) => name)
		.sort()
		.map((name) => path.join(parent, name));
}

/** Returns the most recent backup path, or null if none exist. */
export async function latestBackupPath(dbPath: string): Promise<string | null> {
	return (await listBackups(dbPath)).at(-1) ?? null;
}

/** Removes old backups keeping only the newest `keepCount`. */
export async function pruneBackups(dbPath: string, keepCount: number): Promise<void> {
	const all = await listBackups(dbPath);
	const toRemove = all.slice(0, Math.max(0, all.length - keepCount));
	await Promise.all(toRemove.map((p) => fsPromises.rm(p, { recursive: true, force: true })));
}

/**
 * Creates a backup if none exists or the last one is older than 24 hours.
 * Returns the new backup path, or null when no backup was needed or the database
 * directory does not exist.
 */
export async function runDailyBackupIfNeeded(
	dbPath: string,
	keepCount: number = BACKUP_KEEP,
): Promise<string | null> {
	if (!fs.existsSync(dbPath)) {
		return null;
	}

	const latest = await latestBackupPath(dbPath);
	if (latest !== null) {
		const name = path.basename(latest);
		const prefix = `${path.basename(dbPath)}-backup-`;
		const stamp = name.slice(prefix.length, prefix.length + 18); // "YYYYMMDDTHHMMSSMMM"
		// Parse "20241213T123456789" → "2024-12-13T12:34:56.789Z"
		const iso = `${stamp.slice(0, 4)}-${stamp.slice(4, 6)}-${stamp.slice(6, 8)}T${stamp.slice(9, 11)}:${stamp.slice(11, 13)}:${stamp.slice(13, 15)}.${stamp.slice(15, 18)}Z`;
		const age = Date.now() - new Date(iso).getTime();
		if (age < BACKUP_INTERVAL_MS) {
			return null;
		}
	}

	const backupPath = await backupDataDir(dbPath);
	await pruneBackups(dbPath, keepCount);
	return backupPath;
}

export function startDatabaseBackups(
	dbPath: string,
	runExclusive: <T>(fn: () => Promise<T>) => Promise<T>,
	onError: (error: unknown) => void,
): () => Promise<void> {
	let pending: Promise<void> | undefined;
	const check = (): void => {
		if (pending) return;
		// Copy the data files and WAL while the local engine is idle.
		pending = runExclusive(async () => {
			await runDailyBackupIfNeeded(dbPath);
		})
			.catch(onError)
			.finally(() => {
				pending = undefined;
			});
	};
	check();
	const timer = setInterval(check, HOUR_MS);
	return async () => {
		clearInterval(timer);
		await pending;
	};
}

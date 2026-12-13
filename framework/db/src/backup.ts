import * as fsPromises from "node:fs/promises";
import * as path from "node:path";

const BACKUP_KEEP_HOURLY = 3;
const BACKUP_KEEP_DAILY_DAYS = 7;
const HOUR_MS = 60 * 60 * 1000;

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
		await fsPromises.cp(await fsPromises.realpath(dbPath), copy, { recursive: true });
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

/**
 * Keeps the newest hourly copies and the newest backup per UTC date, including today.
 */
export async function pruneBackupsTiered(dbPath: string): Promise<void> {
	const all = await listBackups(dbPath); // sorted oldest-first
	if (all.length === 0) return;

	const keepSet = new Set<string>();

	// Tier 1: last N hourly copies.
	for (const p of all.slice(-BACKUP_KEEP_HOURLY)) {
		keepSet.add(p);
	}

	// Tier 2: newest backup per UTC day, within the last BACKUP_KEEP_DAILY_DAYS days.
	const prefix = `${path.basename(dbPath)}-backup-`;
	const prefixLen = prefix.length;
	const now = new Date();
	const cutoff = new Date(
		Date.UTC(
			now.getUTCFullYear(),
			now.getUTCMonth(),
			now.getUTCDate() - BACKUP_KEEP_DAILY_DAYS + 1,
		),
	);
	// YYYYMMDD string for cutoff; lexicographic compare works because names are chronological.
	const cutoffStr = cutoff.toISOString().slice(0, 10).replace(/-/g, "");
	const todayStr = now.toISOString().slice(0, 10).replace(/-/g, "");
	// Map date → newest path (oldest-first order means later entries overwrite → newest per day).
	const newestPerDay = new Map<string, string>();
	for (const p of all) {
		const dateStr = path.basename(p).slice(prefixLen, prefixLen + 8); // YYYYMMDD
		if (dateStr >= cutoffStr && dateStr <= todayStr) newestPerDay.set(dateStr, p);
	}
	for (const p of newestPerDay.values()) keepSet.add(p);

	const toRemove = all.filter((p) => !keepSet.has(p));
	await Promise.all(toRemove.map((p) => fsPromises.rm(p, { recursive: true, force: true })));
}

/** Removes hidden staging dirs left behind by a crash during a previous backup. */
export async function pruneStaleStaging(dbPath: string): Promise<void> {
	const parent = path.dirname(dbPath);
	const hiddenPrefix = `.${path.basename(dbPath)}-backup-`;
	let entries: { isDirectory(): boolean; name: string }[];
	try {
		entries = await fsPromises.readdir(parent, { withFileTypes: true, encoding: "utf-8" });
	} catch {
		return;
	}
	const stale = entries
		.filter(
			(entry) =>
				entry.isDirectory() &&
				entry.name.startsWith(hiddenPrefix) &&
				BACKUP_NAME_RE.test(entry.name.slice(hiddenPrefix.length)),
		)
		.map(({ name }) => path.join(parent, name));
	await Promise.all(stale.map((p) => fsPromises.rm(p, { recursive: true, force: true })));
}

async function nextBackupAt(dbPath: string): Promise<number> {
	const latest = await latestBackupPath(dbPath);
	if (latest === null) return 0;
	const prefix = `${path.basename(dbPath)}-backup-`;
	const stamp = path.basename(latest).slice(prefix.length, prefix.length + 18);
	const iso = `${stamp.slice(0, 4)}-${stamp.slice(4, 6)}-${stamp.slice(6, 8)}T${stamp.slice(9, 11)}:${stamp.slice(11, 13)}:${stamp.slice(13, 15)}.${stamp.slice(15, 18)}Z`;
	return Date.parse(iso) + HOUR_MS;
}

export function startDatabaseBackups(
	dbPath: string,
	runExclusive: <T>(fn: () => Promise<T>) => Promise<T>,
	onError: (error: unknown) => void,
): () => Promise<void> {
	if (dbPath === ":memory:") return async () => undefined;

	let stopped = false;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let pending: Promise<void> | undefined;
	const schedule = (when: number): void => {
		if (stopped) return;
		const delay = Math.min(HOUR_MS, Math.max(0, when - Date.now()));
		timer = setTimeout(check, delay);
	};
	const check = (): void => {
		pending = runExclusive(async () => {
			const dueAt = await nextBackupAt(dbPath);
			const now = Date.now();
			if (dueAt > now) return dueAt;
			// Copy the data files and WAL while the local engine is idle.
			await pruneStaleStaging(dbPath);
			await backupDataDir(dbPath);
			await pruneBackupsTiered(dbPath);
			return now + HOUR_MS;
		}).then(schedule, (error: unknown) => {
			onError(error);
			schedule(Date.now() + HOUR_MS);
		});
	};
	check();
	return async () => {
		stopped = true;
		clearTimeout(timer);
		await pending;
	};
}

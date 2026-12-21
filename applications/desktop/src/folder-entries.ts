import * as fs from "node:fs";
import * as path from "node:path";
import { RESERVED_SPACE_NAMES, validateSpaceFolderName } from "@hyperidle/domain-model";

export interface FolderInfo {
	name: string;
	/** Absolute path the symlink resolves to. */
	path: string;
	isGit: boolean;
	isMissing: boolean;
}

export function listFolderEntries(spacePath: string): FolderInfo[] {
	if (!fs.existsSync(spacePath)) return [];
	const results: FolderInfo[] = [];
	for (const entry of fs.readdirSync(spacePath)) {
		if (RESERVED_SPACE_NAMES.has(entry.toLowerCase())) continue;
		const entryPath = path.join(spacePath, entry);
		try {
			const stat = fs.lstatSync(entryPath);
			if (!stat.isSymbolicLink()) continue;
			const target = fs.readlinkSync(entryPath);
			const resolved = path.resolve(spacePath, target);
			const isMissing = !fs.existsSync(entryPath);
			const isGit = !isMissing && fs.existsSync(path.join(entryPath, ".git"));
			results.push({ name: entry, path: resolved, isGit, isMissing });
		} catch {
			// Skip unreadable entries.
		}
	}
	return results;
}

export function addFolderEntry(
	spacePath: string,
	folderPath: string,
	name?: string,
): { ok: boolean; code?: string } {
	const folderName = name ?? path.basename(folderPath);
	const nameError = validateSpaceFolderName(folderName);
	if (nameError) return { ok: false, code: nameError };
	const targetPath = path.join(spacePath, folderName);
	const targetStat = (() => {
		try {
			return fs.lstatSync(targetPath);
		} catch {
			return null;
		}
	})();
	if (targetStat !== null) return { ok: false, code: "CONFLICT" };
	if (!fs.existsSync(folderPath)) return { ok: false, code: "SOURCE_NOT_FOUND" };
	if (!fs.statSync(folderPath).isDirectory()) return { ok: false, code: "SOURCE_NOT_DIRECTORY" };
	fs.mkdirSync(spacePath, { recursive: true });
	fs.symlinkSync(folderPath, targetPath);
	return { ok: true };
}

export function removeFolderEntry(
	spacePath: string,
	folderName: string,
): { ok: boolean; code?: string } {
	if (validateSpaceFolderName(folderName)) return { ok: false, code: "NOT_FOUND" };
	const entryPath = path.join(spacePath, folderName);
	let stat: fs.Stats;
	try {
		stat = fs.lstatSync(entryPath);
	} catch {
		return { ok: false, code: "NOT_FOUND" };
	}
	if (!stat.isSymbolicLink()) return { ok: false, code: "NOT_A_SYMLINK" };
	fs.unlinkSync(entryPath);
	return { ok: true };
}

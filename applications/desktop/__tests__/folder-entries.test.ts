import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { addFolderEntry, listFolderEntries, removeFolderEntry } from "../src/folder-entries.js";

let root: string;
let space: string;
let target: string;

beforeEach(() => {
	root = fs.mkdtempSync(path.join(os.tmpdir(), "folder-entries-"));
	space = path.join(root, "space");
	target = path.join(root, "project");
	fs.mkdirSync(path.join(target, ".git"), { recursive: true });
});

afterEach(() => {
	fs.rmSync(root, { recursive: true, force: true });
});

test.each(["TaSkS", "AGENTS.md"])("refuses to add a managed entry named %s", (name) => {
	expect(addFolderEntry(space, target, name)).toEqual({ ok: false, code: "RESERVED_NAME" });
});

test.each(["TaSkS", "AGENTS.md"])("hides and preserves a managed link named %s", (name) => {
	fs.mkdirSync(space);
	const entry = path.join(space, name);
	fs.symlinkSync(target, entry);
	const folders = listFolderEntries(space);
	const removed = removeFolderEntry(space, name);
	expect(removed).toEqual({ ok: false, code: "NOT_FOUND" });
	expect(fs.readlinkSync(entry)).toBe(target);
	expect(folders).toEqual([]);
});

test.each(["", ".", "..", "a/b", "a\\b", "../outside"])("rejects invalid name %j", (name) => {
	const outside = path.join(root, "outside");
	fs.symlinkSync(target, outside);
	expect(addFolderEntry(space, target, name)).toEqual({ ok: false, code: "INVALID_NAME" });
	fs.mkdirSync(space);
	expect(removeFolderEntry(space, name)).toEqual({ ok: false, code: "NOT_FOUND" });
	expect(fs.readlinkSync(outside)).toBe(target);
});

test("creates the space and lists and removes an ordinary link", () => {
	expect(addFolderEntry(space, target)).toEqual({ ok: true });
	expect(listFolderEntries(space)).toEqual([
		{ name: "project", path: target, isGit: true, isMissing: false },
	]);
	expect(removeFolderEntry(space, "project")).toEqual({ ok: true });
	expect(listFolderEntries(space)).toEqual([]);
	expect(fs.statSync(target).isDirectory()).toBe(true);
});

test("lists and removes a dangling link without replacing it on add", () => {
	fs.mkdirSync(space);
	const missing = path.join(root, "missing");
	fs.symlinkSync(missing, path.join(space, "missing"));
	expect(listFolderEntries(space)).toEqual([
		{ name: "missing", path: missing, isGit: false, isMissing: true },
	]);
	expect(addFolderEntry(space, target, "missing")).toEqual({ ok: false, code: "CONFLICT" });
	expect(removeFolderEntry(space, "missing")).toEqual({ ok: true });
	expect(listFolderEntries(space)).toEqual([]);
});

test("skips real directories and leaves them on removal", () => {
	const directory = path.join(space, "real");
	fs.mkdirSync(directory, { recursive: true });
	expect(listFolderEntries(space)).toEqual([]);
	expect(removeFolderEntry(space, "real")).toEqual({ ok: false, code: "NOT_A_SYMLINK" });
	expect(fs.statSync(directory).isDirectory()).toBe(true);
});

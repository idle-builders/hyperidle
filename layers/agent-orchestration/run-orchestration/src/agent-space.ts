/**
 * Agent spaces — persistent per-agent directories on this computer.
 *
 * Each agent gets one root directory; runs put working folders inside it
 * rather than spinning up a fresh temp directory each time.
 */

import { createHash } from "node:crypto";
import { existsSync, mkdirSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { RunnerDb } from "@hyperidle/runner-db";
import { readAgentRunConfig, writeAgentRunConfig } from "./agent-run-config-store.js";

/**
 * Root directory for all agent spaces on this computer.
 *
 * Override with `HYPERIDLE_SPACES_DIR` for tests or alternative installs;
 * defaults to `~/HyperIdle`.
 */
export function spacesRoot(): string {
	return process.env.HYPERIDLE_SPACES_DIR ?? path.join(os.homedir(), "HyperIdle");
}

/**
 * Sanitize a name for use as a directory component.
 * Strips leading/trailing whitespace, replaces slashes and control chars,
 * collapses runs of spaces to a single hyphen.
 */
function sanitizeName(name: string): string {
	return (
		name
			.trim()
			// Filesystem-forbidden characters and Unicode control characters (Cc category).
			.replace(/[/\\<>:"|?*]/g, "")
			.replace(/\p{Cc}/gu, "")
			.replace(/\s+/g, "-")
			.replace(/^-+|-+$/g, "")
			.slice(0, 64) || "agent"
	);
}

/**
 * The space every run of one owner shares — `<root>/Claude-for-Pat` for "Claude for Pat" — so a
 * repo linked there once is seen by all of that owner's runs. Each run works in its own folder
 * inside it, so sharing the name is the point, not a collision.
 */
export function runSpacePath(runName: string): string {
	return path.join(spacesRoot(), sanitizeName(runName));
}

/** Six-character hex suffix derived deterministically from an agent id. */
function agentIdSuffix(agentId: string): string {
	return createHash("sha1").update(agentId).digest("hex").slice(0, 6);
}

/**
 * Find a directory name that does not collide with any existing path under
 * `root`. On collision appends a short id derived from the agent id
 * (e.g. `Eve-3f9a2c`) rather than a numeric counter.
 */
function collisionFreeDir(root: string, base: string, agentId: string): string {
	const candidate = path.join(root, base);
	if (!existsSync(candidate)) return candidate;
	const suffix = agentIdSuffix(agentId);
	const withSuffix = path.join(root, `${base}-${suffix}`);
	if (!existsSync(withSuffix)) return withSuffix;
	throw new Error(`No free directory for '${base}' under '${root}'`);
}

/**
 * Ensure the agent's space directory exists and return its path.
 *
 * - If the agent's run-config already has a `spacePath`, return it (and ensure
 *   the directory exists on disk).
 * - Otherwise pick `<root>/<sanitizedName>` with collision avoidance, create
 *   it, persist the path, and return it.
 *
 * Uses `currentSpacePath` (already-read from the run config) to avoid a
 * second DB round-trip in callers that have read the config themselves.
 * Pass `overrideRoot` to use a specific spaces base directory instead of
 * `HYPERIDLE_SPACES_DIR` — useful for tooling that manages its own paths.
 */
export async function ensureAgentSpace(
	db: RunnerDb,
	agentId: string,
	agentName: string,
	currentSpacePath?: string | null,
	overrideRoot?: string,
): Promise<string> {
	// Use the passed-in value if available; otherwise read from DB.
	const spacePath =
		currentSpacePath !== undefined
			? currentSpacePath
			: (await readAgentRunConfig(db, agentId)).spacePath;

	if (spacePath) {
		mkdirSync(spacePath, { recursive: true });
		return spacePath;
	}

	const root = overrideRoot ?? spacesRoot();
	mkdirSync(root, { recursive: true });
	const newPath = collisionFreeDir(root, sanitizeName(agentName), agentId);
	mkdirSync(newPath, { recursive: true });

	await writeAgentRunConfig(db, agentId, { spacePath: newPath });
	return newPath;
}

/** Reject an id that would escape or misname a directory component. */
function validateDirId(id: string, label: string): void {
	if (!id) throw new Error(`deriveWorkingFolder: ${label} must not be empty`);
	if (id === "." || id === "..")
		throw new Error(`deriveWorkingFolder: ${label} must not be '.' or '..'`);
	if (id.includes("/") || id.includes("\\"))
		throw new Error(`deriveWorkingFolder: ${label} must not contain path separators`);
}

/**
 * Derive the working folder for a session inside an agent's space.
 *
 * Priority:
 *   1. `resume.sandboxPath` — resumed session reuses the original folder.
 *   2. `taskId`             — `<space>/tasks/<taskId>/`
 *   3. `subscriptionId`     — `<space>/subscriptions/<subscriptionId>/`
 *   4. `callingThreadId`    — `<space>/conversations/<callingThreadId>/`, with a subfolder for each program run
 *
 * Every real run carries one of these; a session with none is a caller bug.
 * taskId, subscriptionId, and callingThreadId must be non-empty and must not
 * contain path separators or be '.' / '..'.
 */
export function deriveWorkingFolder(
	spacePath: string,
	params: {
		taskId?: string | null;
		callingThreadId?: string;
		conversationRunId?: string;
		subscriptionId?: string | null;
		resumeSandboxPath?: string | null;
	},
): string {
	if (params.resumeSandboxPath) return params.resumeSandboxPath;
	if (params.taskId) {
		validateDirId(params.taskId, "taskId");
		return path.join(spacePath, "tasks", params.taskId);
	}
	if (params.subscriptionId) {
		validateDirId(params.subscriptionId, "subscriptionId");
		return path.join(spacePath, "subscriptions", params.subscriptionId);
	}
	if (params.callingThreadId) {
		validateDirId(params.callingThreadId, "callingThreadId");
		const threadPath = path.join(spacePath, "conversations", params.callingThreadId);
		if (!params.conversationRunId) return threadPath;
		validateDirId(params.conversationRunId, "conversationRunId");
		return path.join(threadPath, params.conversationRunId);
	}
	throw new Error(
		"deriveWorkingFolder: session has no taskId, subscriptionId, callingThreadId, or resumeSandboxPath",
	);
}

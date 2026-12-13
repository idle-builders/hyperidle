import * as fs from "node:fs";
import * as path from "node:path";
import { createLogger } from "@hyperidle/diagnostics";
import type { TaskView } from "@hyperidle/domain-model";
import { listSessions, readAgentRunConfig } from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";
import { hasLiveRunOnStream } from "@hyperidle/session-requests";
import { createGitRunner } from "../git-runner.js";
import type { CoreDoor } from "./core-door.js";

const logger = createLogger({ pkg: "agent-orchestration.runner" });

/** Task states that mean no run will ever start for the task again. */
const TERMINAL_TASK_STATES = new Set(["done", "killed"]);

/**
 * Scan every task directory inside the agent's space and remove git worktrees
 * for any task core says is done or killed.
 *
 * Best-effort: each per-task failure is logged and skipped. Called at runner
 * start and after each inbox pass so stale worktrees are reclaimed promptly
 * without depending on any single code path closing the task.
 *
 * Uses `readAgentRunConfig` (never creates the space) so a fresh agent whose
 * space was never written is a no-op.
 */
export async function cleanupFinishedTaskWorktrees(
	db: RunnerDb,
	agentId: string,
	door: CoreDoor,
	key: string,
): Promise<void> {
	const config = await readAgentRunConfig(db, agentId);
	if (!config.spacePath) return;

	const tasksDir = path.join(config.spacePath, "tasks");
	if (!fs.existsSync(tasksDir)) return;

	let taskDirs: fs.Dirent[];
	try {
		taskDirs = fs.readdirSync(tasksDir, { withFileTypes: true }).filter((e) => e.isDirectory());
	} catch {
		return;
	}

	for (const taskDir of taskDirs) {
		const taskId = taskDir.name;
		try {
			const opened = await door.call<TaskView>(key, "open_task", { id: taskId });
			if (!opened.ok) continue;
			if (!TERMINAL_TASK_STATES.has(opened.data.task.state)) continue;

			// A run can mark the task done before it finishes using its checkout.
			const [active] = await listSessions(db, { taskId, state: "active", limit: 1 });
			if (active || (await hasLiveRunOnStream(db, undefined, `task:${taskId}`))) continue;

			await removeWorktreesInFolder(agentId, taskId, path.join(tasksDir, taskId));
		} catch (err) {
			logger.warn("cleanupFinishedTaskWorktrees: cleanup for task failed", {
				agentId,
				taskId,
				error: err instanceof Error ? err.message : String(err),
			});
		}
	}
}

/**
 * Read the branch name from a worktree's per-worktree gitdir.
 * Returns null when the gitdir has no branch ref (detached HEAD or unreadable).
 */
function readBranchFromGitDir(gitDir: string): string | null {
	try {
		const headContent = fs.readFileSync(path.join(gitDir, "HEAD"), "utf8").trim();
		const m = headContent.match(/^ref: refs\/heads\/(.+)$/);
		return m?.[1] ?? null;
	} catch {
		return null;
	}
}

/**
 * Remove every git worktree found directly inside `workingFolder`.
 * Non-force: if a worktree has uncommitted changes the removal is skipped (logged).
 */
async function removeWorktreesInFolder(
	agentId: string,
	taskId: string,
	workingFolder: string,
): Promise<void> {
	if (!fs.existsSync(workingFolder)) return;

	let entries: fs.Dirent[];
	try {
		entries = fs.readdirSync(workingFolder, { withFileTypes: true });
	} catch {
		return;
	}

	for (const entry of entries) {
		if (!entry.isDirectory()) continue;
		const subdir = path.join(workingFolder, entry.name);
		const dotGit = path.join(subdir, ".git");

		let dotGitContent: string;
		try {
			const stat = fs.statSync(dotGit);
			if (!stat.isFile()) continue;
			dotGitContent = fs.readFileSync(dotGit, "utf8").trim();
		} catch {
			continue;
		}

		const match = dotGitContent.match(/^gitdir:\s*(.+)$/);
		if (!match?.[1]) continue;
		const gitDir = path.resolve(subdir, match[1].trim());

		const sep = path.sep;
		if (!gitDir.includes(`${sep}worktrees${sep}`)) continue;

		const mainRepo = path.resolve(gitDir, "../../..");

		// Read branch name before removal — the gitdir entry disappears after worktreeRemove.
		const branchToDelete = readBranchFromGitDir(gitDir);

		const gitRunner = createGitRunner(mainRepo);
		try {
			await gitRunner.worktreeRemove(subdir);
		} catch (err) {
			logger.warn("cleanupFinishedTaskWorktrees: worktree remove failed", {
				agentId,
				taskId,
				subdir,
				error: err instanceof Error ? err.message : String(err),
			});
			continue;
		}

		// Delete the branch when no agent commits were made; keep it when work was done.
		if (branchToDelete) {
			try {
				if (!(await gitRunner.branchHasUniqueCommits(branchToDelete))) {
					await gitRunner.branchDelete(branchToDelete);
				}
			} catch (err) {
				logger.warn("cleanupFinishedTaskWorktrees: branch delete failed", {
					agentId,
					taskId,
					branch: branchToDelete,
					error: err instanceof Error ? err.message : String(err),
				});
			}
		}
	}
}

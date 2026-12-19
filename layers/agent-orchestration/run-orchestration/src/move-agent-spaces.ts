/**
 * Move agent spaces out of an old root into the current one.
 *
 * Spaces under the old visible `~/HyperIdle` move to the hidden root, keeping their
 * names. Everything that holds the old absolute path follows: saved space, session
 * and queued-resume paths, git worktrees mounted in session folders, and Claude's
 * per-folder resume history. A move cut short finishes on the next start.
 */

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import {
	agentRunConfig,
	type RunnerDb,
	type RunnerWriteExecutor,
	sessions,
} from "@hyperidle/runner-db";
import { eq, like } from "drizzle-orm";

/**
 * The folder name Claude Code files a session's history under: its working folder's
 * real path with every non-alphanumeric character replaced by `-`.
 *
 * @lore: claude project dir — Claude keys resume history by the cwd's real path; --resume from another folder finds nothing
 */
export function claudeProjectDirName(folder: string): string {
	return folder.replace(/[^a-zA-Z0-9]/g, "-");
}

function realPathOrSelf(p: string): string {
	try {
		return fs.realpathSync(p);
	} catch {
		return p;
	}
}

function renameIfPresent(from: string, to: string): void {
	if (!fs.existsSync(from) || fs.existsSync(to)) return;
	fs.mkdirSync(path.dirname(to), { recursive: true });
	fs.renameSync(from, to);
}

/**
 * Reconnect every git worktree directly inside `folder` with its main repo. A repo
 * kept inside the space moved too, so its pointer is rewritten before git repairs
 * the link back.
 */
function repairWorktrees(folder: string, oldSpace: string, newSpace: string): void {
	if (!fs.existsSync(folder)) return;
	for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
		if (!entry.isDirectory()) continue;
		const dir = path.join(folder, entry.name);
		const dotGit = path.join(dir, ".git");
		if (!(fs.existsSync(dotGit) && fs.statSync(dotGit).isFile())) continue;
		const gitDir = /^gitdir: (.+)$/.exec(fs.readFileSync(dotGit, "utf8").trim())?.[1];
		if (gitDir?.startsWith(`${oldSpace}${path.sep}`)) {
			fs.writeFileSync(dotGit, `gitdir: ${newSpace}${gitDir.slice(oldSpace.length)}\n`);
		}
		execFileSync("git", ["worktree", "repair"], { cwd: dir, stdio: "ignore" });
	}
}

export async function moveAgentSpaces(
	db: RunnerDb,
	opts: {
		readonly from: string;
		readonly to: string;
		readonly claudeHome: string;
		/** Point queued resumes of `sessionId` at its moved folder. */
		readonly moveResumeSandboxPath: (
			tx: RunnerWriteExecutor,
			agentId: string,
			sessionId: string,
			sandboxPath: string,
		) => Promise<void>;
	},
): Promise<void> {
	const from = path.resolve(opts.from);
	const to = path.resolve(opts.to);
	if (from === to) return;

	const rows = await db
		.select({ agentId: agentRunConfig.agentUserId, spacePath: agentRunConfig.spacePath })
		.from(agentRunConfig)
		.where(like(agentRunConfig.spacePath, `${from}${path.sep}%`));

	for (const { agentId, spacePath: oldSpace } of rows) {
		if (!oldSpace || path.dirname(oldSpace) !== from) continue;
		const newSpace = path.join(to, path.basename(oldSpace));
		if (fs.existsSync(newSpace) && fs.existsSync(oldSpace)) {
			throw new Error(`moveAgentSpaces: both '${oldSpace}' and '${newSpace}' exist`);
		}

		const agentSessions = await db
			.select({ id: sessions.id, sandbox: sessions.sandboxSnapshot })
			.from(sessions)
			.where(eq(sessions.agentId, agentId));
		const moved = agentSessions.flatMap(({ id, sandbox }) =>
			sandbox?.startsWith(`${oldSpace}${path.sep}`)
				? [{ id, oldSandbox: sandbox, realOld: realPathOrSelf(sandbox) }]
				: [],
		);

		// Agents sharing one space: the first moves it, the rest only follow it.
		if (fs.existsSync(oldSpace)) {
			fs.mkdirSync(to, { recursive: true });
			fs.renameSync(oldSpace, newSpace);
		}

		await db.transaction(async (tx) => {
			for (const { id, oldSandbox, realOld } of moved) {
				const newSandbox = newSpace + oldSandbox.slice(oldSpace.length);
				const realNew = realPathOrSelf(newSandbox);
				for (const projects of [
					path.join(opts.claudeHome, "projects"),
					path.join(newSpace, ".claude", "projects"),
				]) {
					renameIfPresent(
						path.join(projects, claudeProjectDirName(realOld)),
						path.join(projects, claudeProjectDirName(realNew)),
					);
				}
				repairWorktrees(newSandbox, oldSpace, newSpace);
				await tx.update(sessions).set({ sandboxSnapshot: newSandbox }).where(eq(sessions.id, id));
				await opts.moveResumeSandboxPath(tx, agentId, id, newSandbox);
			}
			await tx
				.update(agentRunConfig)
				.set({ spacePath: newSpace })
				.where(eq(agentRunConfig.agentUserId, agentId));
		});
	}
}

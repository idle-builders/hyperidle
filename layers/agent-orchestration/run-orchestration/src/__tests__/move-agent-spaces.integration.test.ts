/**
 * Agent spaces move from the old visible root (~/HyperIdle) to the hidden one
 * (~/.hyperidle/spaces): folders on disk, the saved paths, git worktree links,
 * and Claude's resume history all follow, so existing agents keep working.
 */

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { agentRunConfig, agentSessionRequests, sessions } from "@hyperidle/runner-db";
import { moveResumeSandboxPath } from "@hyperidle/session-requests";
import { eq } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, test } from "../__testing__/test-fixtures.js";
import { claudeProjectDirName, moveAgentSpaces } from "../move-agent-spaces.js";

const NOW = "2026-12-19T00:00:00.000Z";

function git(cwd: string, ...args: string[]): string {
	return execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
}

describe("moveAgentSpaces", () => {
	let tmp: string;
	let from: string;
	let to: string;
	let claudeHome: string;

	beforeEach(() => {
		tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hi-move-spaces-")));
		from = path.join(tmp, "HyperIdle");
		to = path.join(tmp, ".hyperidle", "spaces");
		claudeHome = path.join(tmp, ".claude");
		fs.mkdirSync(from, { recursive: true });
	});

	afterEach(() => {
		fs.rmSync(tmp, { recursive: true, force: true });
	});

	test("moves the folder and rewrites the agent's saved paths", async ({ runnerDb }) => {
		const oldSpace = path.join(from, "Builder");
		const oldSandbox = path.join(oldSpace, "conversations", "thr-1");
		fs.mkdirSync(oldSandbox, { recursive: true });
		fs.writeFileSync(path.join(oldSandbox, "notes.md"), "kept");
		await runnerDb.insert(agentRunConfig).values({ agentUserId: "a1", spacePath: oldSpace });
		await runnerDb.insert(sessions).values({
			id: "s1",
			agentId: "a1",
			modelTier: "standard",
			startedAt: NOW,
			state: "completed",
			sandboxSnapshot: oldSandbox,
		});

		await moveAgentSpaces(runnerDb, { from, to, claudeHome, moveResumeSandboxPath });

		const newSpace = path.join(to, "Builder");
		const newSandbox = path.join(newSpace, "conversations", "thr-1");
		expect(fs.existsSync(oldSpace)).toBe(false);
		expect(fs.readFileSync(path.join(newSandbox, "notes.md"), "utf8")).toBe("kept");
		const [config] = await runnerDb
			.select()
			.from(agentRunConfig)
			.where(eq(agentRunConfig.agentUserId, "a1"));
		expect(config?.spacePath).toBe(newSpace);
		const [session] = await runnerDb.select().from(sessions).where(eq(sessions.id, "s1"));
		expect(session?.sandboxSnapshot).toBe(newSandbox);
	});

	test("leaves an agent whose space is outside the old root alone", async ({ runnerDb }) => {
		const elsewhere = path.join(tmp, "custom", "Ops");
		fs.mkdirSync(elsewhere, { recursive: true });
		await runnerDb.insert(agentRunConfig).values({ agentUserId: "a2", spacePath: elsewhere });

		await moveAgentSpaces(runnerDb, { from, to, claudeHome, moveResumeSandboxPath });

		const [config] = await runnerDb
			.select()
			.from(agentRunConfig)
			.where(eq(agentRunConfig.agentUserId, "a2"));
		expect(config?.spacePath).toBe(elsewhere);
		expect(fs.existsSync(elsewhere)).toBe(true);
	});

	test("Claude resume history follows the moved session folder", async ({ runnerDb }) => {
		const oldSpace = path.join(from, "Growth");
		const oldSandbox = path.join(oldSpace, "tasks", "t-1");
		fs.mkdirSync(oldSandbox, { recursive: true });
		await runnerDb.insert(agentRunConfig).values({ agentUserId: "a3", spacePath: oldSpace });
		await runnerDb.insert(sessions).values({
			id: "s3",
			agentId: "a3",
			modelTier: "standard",
			startedAt: NOW,
			state: "completed",
			sandboxSnapshot: oldSandbox,
		});
		// Owner login keeps history in claudeHome; own login inside the space's .claude.
		const ownerHistory = path.join(claudeHome, "projects", claudeProjectDirName(oldSandbox));
		const ownHistory = path.join(oldSpace, ".claude", "projects", claudeProjectDirName(oldSandbox));
		for (const dir of [ownerHistory, ownHistory]) {
			fs.mkdirSync(dir, { recursive: true });
			fs.writeFileSync(path.join(dir, "native-1.jsonl"), "{}");
		}

		await moveAgentSpaces(runnerDb, { from, to, claudeHome, moveResumeSandboxPath });

		const newSandbox = path.join(to, "Growth", "tasks", "t-1");
		const newName = claudeProjectDirName(newSandbox);
		expect(fs.existsSync(path.join(claudeHome, "projects", newName, "native-1.jsonl"))).toBe(true);
		expect(
			fs.existsSync(path.join(to, "Growth", ".claude", "projects", newName, "native-1.jsonl")),
		).toBe(true);
	});

	test("a queued review resume follows its session's moved folder", async ({ runnerDb }) => {
		const oldSpace = path.join(from, "Reviewer");
		const oldSandbox = path.join(oldSpace, "tasks", "t-5");
		fs.mkdirSync(oldSandbox, { recursive: true });
		await runnerDb.insert(agentRunConfig).values({ agentUserId: "a5", spacePath: oldSpace });
		await runnerDb.insert(sessions).values({
			id: "s5",
			agentId: "a5",
			modelTier: "standard",
			startedAt: NOW,
			state: "completed",
			sandboxSnapshot: oldSandbox,
		});
		await runnerDb.insert(agentSessionRequests).values({
			id: "r5",
			sourceKind: "review_resume",
			sourceId: "msg-5",
			streamId: "review_resume:msg-5",
			agentId: "a5",
			promptMode: "resume",
			sourceCorrelationJson: "{}",
			idempotencyKey: "k5",
			status: "pending",
			createdAt: NOW,
			updatedAt: NOW,
			payloadJson: JSON.stringify({ resume: { sessionId: "s5", sandboxPath: oldSandbox } }),
		});

		await moveAgentSpaces(runnerDb, { from, to, claudeHome, moveResumeSandboxPath });

		const [request] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, "r5"));
		expect(JSON.parse(request?.payloadJson ?? "{}").resume.sandboxPath).toBe(
			path.join(to, "Reviewer", "tasks", "t-5"),
		);
	});

	test.for([
		["a repo outside the space", false],
		["a repo kept inside the space", true],
	])("a git worktree of %s still works after the move", async ([, repoInSpace], { runnerDb }) => {
		const oldSpace = path.join(from, "Coder");
		const repo = repoInSpace ? path.join(oldSpace, "app") : path.join(tmp, "repo");
		fs.mkdirSync(repo, { recursive: true });
		git(repo, "init", "-q", "-b", "main");
		git(
			repo,
			"-c",
			"user.email=t@t",
			"-c",
			"user.name=t",
			"commit",
			"-q",
			"--allow-empty",
			"-m",
			"init",
		);
		const oldSandbox = path.join(oldSpace, "conversations", "thr-9");
		fs.mkdirSync(oldSandbox, { recursive: true });
		git(repo, "worktree", "add", "-q", "-b", "work", path.join(oldSandbox, "repo"));
		await runnerDb.insert(agentRunConfig).values({ agentUserId: "a4", spacePath: oldSpace });
		await runnerDb.insert(sessions).values({
			id: "s4",
			agentId: "a4",
			modelTier: "standard",
			startedAt: NOW,
			state: "completed",
			sandboxSnapshot: oldSandbox,
		});

		await moveAgentSpaces(runnerDb, { from, to, claudeHome, moveResumeSandboxPath });

		const newRepo = repoInSpace ? path.join(to, "Coder", "app") : repo;
		const newWorktree = path.join(to, "Coder", "conversations", "thr-9", "repo");
		expect(git(newWorktree, "rev-parse", "--abbrev-ref", "HEAD")).toBe("work");
		expect(git(newRepo, "worktree", "list", "--porcelain")).toContain(`worktree ${newWorktree}`);
	});
});

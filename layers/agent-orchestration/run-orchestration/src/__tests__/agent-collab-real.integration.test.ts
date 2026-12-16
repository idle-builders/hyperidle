/**
 * Agent collaboration — real binary proof.
 *
 * LOCAL-ONLY LANE: needs real claude and codex binaries and LLM credentials.
 * Never a GitHub Actions job.
 *
 * Claude (owner) runs first with a task session. Its sandbox has a git worktree
 * for the shared repo. Codex (non-owner collaborator) runs second: the provisioner
 * detects the owner's sandbox from the sessions table and symlinks the shared repo
 * into the collaborator's working folder so both agents work in the same files.
 *
 * @lore: MCP bridge fails gracefully with a warn — sessions run without tools; this test relies on natural-completion with no tools so the MCP stubs never fire
 */
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, users } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { createLocalAdapterPool } from "@hyperidle/harness-registry";
import { requireHarnessAuthed } from "@hyperidle/harness-registry/test-fixtures";
import {
	HARNESS_TEST_MODELS,
	requireHarness,
	stopAllLiveHarnessSessions,
} from "@hyperidle/harness-registry/test-utils";
import { agentRunConfig, sessions } from "@hyperidle/runner-db";
import { desc, eq } from "drizzle-orm";
import { afterEach, describe, vi } from "vitest";
import { createGitRunner } from "../../../src/git-runner.js";
import {
	buildRunningHarnessPorts,
	expect,
	type ProvisionSessionDeps,
	type ProvisionSessionParams,
	test,
} from "../__testing__/test-fixtures.js";
import { createProvisioner } from "../provisioner.js";

const TASK_ID = "COLLAB-REAL-7391";
const TEAM_ID = "team-collab-real";
const THREAD_ID = "thread-collab-real";
const REPO_NAME = "shared-repo";
const CODEWORD_FILE = "handoff.txt";
const CODEWORD = "SHARED_WORKTREE_OK";
/** Minimal AGENTS.md that suppresses tool use so the session ends naturally without MCP. */
const MINIMAL_MD =
	"You are in an automated integration test. Reply with exactly one word: OK. Do not run any tools or explore the sandbox.\n";

/** Init a bare-minimum git repo with one commit. */
function initRepo(dir: string): void {
	execFileSync("git", ["init", "--quiet"], { cwd: dir });
	execFileSync("git", ["config", "user.email", "test@test.com"], { cwd: dir });
	execFileSync("git", ["config", "user.name", "Test"], { cwd: dir });
	fs.writeFileSync(path.join(dir, CODEWORD_FILE), CODEWORD, "utf-8");
	execFileSync("git", ["add", "."], { cwd: dir });
	execFileSync("git", ["commit", "--quiet", "-m", "init"], { cwd: dir });
}

describe("agent collaboration — real binary", () => {
	requireHarness("claude");
	requireHarness("codex");

	afterEach(() => {
		stopAllLiveHarnessSessions();
	});

	test("non-owner collaborator's sandbox gets a symlink to the owner's repo worktree", async ({
		db,
		runnerDb,
	}) => {
		await requireHarnessAuthed("claude");
		await requireHarnessAuthed("codex");

		const claudeAgentId = "collab-real-claude-1";
		const codexAgentId = "collab-real-codex-1";
		const claudeModel = HARNESS_TEST_MODELS.claude.model;
		const codexModel = HARNESS_TEST_MODELS.codex.model;

		await (db as HyperIdleDb).insert(users).values([
			{
				id: claudeAgentId,
				kind: "ai",
				name: "Claude Owner Agent",
				role: "builder",
				status: "active",
				createdAt: new Date().toISOString(),
			},
			{
				id: codexAgentId,
				kind: "ai",
				name: "Codex Collaborator Agent",
				role: "builder",
				status: "active",
				createdAt: new Date().toISOString(),
			},
		]);
		await runnerDb.insert(agentRunConfig).values([
			{ agentUserId: claudeAgentId, harnessType: "claude-code", modelId: claudeModel },
			{ agentUserId: codexAgentId, harnessType: "codex", modelId: codexModel },
		]);

		const pool = await createLocalAdapterPool();
		const baseDir = fs.mkdtempSync(path.join(os.tmpdir(), "collab-real-base-"));
		vi.stubEnv("HYPERIDLE_SPACES_DIR", baseDir);

		const repoDir = path.join(baseDir, "git-origin");
		fs.mkdirSync(repoDir, { recursive: true });
		initRepo(repoDir);

		// Space folder for each agent: a symlink to the shared git repo.
		const claudeSpace = path.join(baseDir, claudeAgentId);
		const codexSpace = path.join(baseDir, codexAgentId);
		fs.mkdirSync(claudeSpace, { recursive: true });
		fs.mkdirSync(codexSpace, { recursive: true });
		fs.symlinkSync(repoDir, path.join(claudeSpace, REPO_NAME));
		fs.symlinkSync(repoDir, path.join(codexSpace, REPO_NAME));

		const makePorts = () =>
			buildRunningHarnessPorts({
				assembleAgentContext: async () => ({ itemCount: 0, durationMs: 0, manifestPath: "" }),
				writeSandboxAgentsMd: (sandboxPath: string) => {
					fs.mkdirSync(sandboxPath, { recursive: true });
					fs.writeFileSync(path.join(sandboxPath, "AGENTS.md"), MINIMAL_MD);
					fs.writeFileSync(path.join(sandboxPath, "CLAUDE.md"), MINIMAL_MD);
				},
			});

		const deps: ProvisionSessionDeps = {
			db: runnerDb,
			eventBus: new EventBus(),
			adapterPool: pool,
			gitRunnerFactory: (repo: string) => createGitRunner(repo),
		};

		try {
			// ── Turn 1: claude owns the task ─────────────────────────────────────────────────
			const claudeParams: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: claudeAgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
				callingThreadId: undefined,
				transcript: [{ role: "user", content: "Reply with exactly one word: OK." }],
				requestContext: {
					requestId: "collab-task-req-1",
					sourceKind: "task",
					sourceId: TASK_ID,
					sourceCorrelation: { taskId: TASK_ID, teamId: TEAM_ID, threadId: THREAD_ID },
				},
			};

			const claudeAdmitted = await createProvisioner(makePorts()).admit(deps, claudeParams);
			await createProvisioner(makePorts()).run(deps, claudeParams, claudeAdmitted);

			const [claudeSess] = await runnerDb
				.select({ sandboxSnapshot: sessions.sandboxSnapshot, state: sessions.state })
				.from(sessions)
				.where(eq(sessions.agentId, claudeAgentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(claudeSess?.state, "claude session must end in done state").toBe("done");
			expect(claudeSess?.sandboxSnapshot, "claude must record sandboxSnapshot").toBeTruthy();

			const claudeSandbox = claudeSess?.sandboxSnapshot ?? "";
			const claudeRepoPath = path.join(claudeSandbox, REPO_NAME);
			expect(
				fs.existsSync(claudeRepoPath),
				"claude's git worktree must be on disk after the session",
			).toBe(true);
			expect(
				fs.existsSync(path.join(claudeRepoPath, CODEWORD_FILE)),
				"codeword file must be present in claude's worktree",
			).toBe(true);

			// ── Turn 2: codex collaborates on the same task ───────────────────────────────────
			const codexParams: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: codexAgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
				callingThreadId: THREAD_ID,
				transcript: [{ role: "user", content: "Reply with exactly one word: OK." }],
				requestContext: {
					requestId: "collab-thread-req-1",
					sourceKind: "assistant",
					sourceId: "collab-msg-1",
					sourceCorrelation: {
						threadId: THREAD_ID,
						messageId: "collab-msg-1",
						userId: "user-1",
						agentId: codexAgentId,
					},
				},
			};

			const codexAdmitted = await createProvisioner(makePorts()).admit(deps, codexParams);
			await createProvisioner(makePorts()).run(deps, codexParams, codexAdmitted);

			const [codexSess] = await runnerDb
				.select({ sandboxSnapshot: sessions.sandboxSnapshot, state: sessions.state })
				.from(sessions)
				.where(eq(sessions.agentId, codexAgentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(codexSess?.state, "codex session must end in done state").toBe("done");
			expect(codexSess?.sandboxSnapshot, "codex must record sandboxSnapshot").toBeTruthy();

			const codexSandbox = codexSess?.sandboxSnapshot ?? "";
			const codexRepoPath = path.join(codexSandbox, REPO_NAME);

			// The key assertion: codex's repo mount is a symlink to claude's worktree.
			const lstat = fs.lstatSync(codexRepoPath);
			expect(
				lstat.isSymbolicLink(),
				"codex's repo mount must be a symlink (not a worktree) pointing at claude's copy",
			).toBe(true);
			expect(
				fs.readlinkSync(codexRepoPath),
				"symlink target must be claude's repo worktree path",
			).toBe(claudeRepoPath);

			// The file claude's worktree has is visible through codex's symlink.
			expect(
				fs.existsSync(path.join(codexRepoPath, CODEWORD_FILE)),
				"codeword file must be visible through codex's symlink",
			).toBe(true);
			expect(
				fs.readFileSync(path.join(codexRepoPath, CODEWORD_FILE), "utf-8"),
				"codeword file content must be accessible through the shared mount",
			).toBe(CODEWORD);
		} finally {
			vi.unstubAllEnvs();
			try {
				fs.rmSync(baseDir, { recursive: true, force: true });
			} catch {
				// Ignore cleanup errors — test result is not affected.
			}
		}
	}, 300_000);
});

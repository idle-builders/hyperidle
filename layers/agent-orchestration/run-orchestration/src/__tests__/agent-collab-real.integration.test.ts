/**
 * Agent collaboration — full 3-turn proof through the real path.
 *
 * LOCAL-ONLY: needs real claude+codex binaries and LLM credentials.
 * Never a GitHub Actions job.
 *
 * Turn 1: claude (owner, sourceKind="task") writes collab-step1.txt in its
 * shared repo worktree. Turn 2: codex (non-owner, sourceKind="assistant", same
 * taskId) gets the owner's repo symlinked in (Phase 4.5) and writes
 * collab-step2.txt into the same worktree through the symlink. Turn 3: claude
 * resumes from Turn 1's harnessSessionId and writes collab-step3.txt. A third
 * agent (abort via onBeforeHarnessStart) confirms Phase 4.5 targets the owner's
 * sandbox, not the first collaborator's — proving the sourceKind="task" lookup.
 *
 * Assertions: session rows carry correct taskId and resume target; all three
 * files exist in the shared worktree with expected content.
 *
 * @lore: MCP bridge fails gracefully with a warn — sessions run without tools; this test relies on file-write instructions that do not require MCP
 */
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, users } from "@hyperidle/db";
import type { BakedSessionResumeRequest } from "@hyperidle/domain-model";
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
const STEP1_FILE = "collab-step1.txt";
const STEP2_FILE = "collab-step2.txt";
const STEP3_FILE = "collab-step3.txt";
const STEP1_TEXT = "STEP1_DONE";
const STEP2_TEXT = "STEP2_DONE";
const STEP3_TEXT = "STEP3_DONE";

/** Init a minimal git repo with one commit. */
function initRepo(dir: string): void {
	execFileSync("git", ["init", "--quiet"], { cwd: dir });
	execFileSync("git", ["config", "user.email", "test@test.com"], { cwd: dir });
	execFileSync("git", ["config", "user.name", "Test"], { cwd: dir });
	fs.writeFileSync(path.join(dir, "README.md"), "# shared-repo\n");
	execFileSync("git", ["add", "."], { cwd: dir });
	execFileSync("git", ["commit", "--quiet", "-m", "init"], { cwd: dir });
}

/** AGENTS.md / CLAUDE.md content that sets the test execution context. */
function makeAgentsMd(): string {
	return [
		"You are in an automated integration test.",
		"Follow the user's instruction exactly. Do not explore the sandbox unless asked.",
		"Do not run git commands. After completing the requested task, stop immediately.",
	].join("\n");
}

describe("agent collaboration — full 3-turn scenario", () => {
	requireHarness("claude");
	requireHarness("codex");

	afterEach(() => {
		stopAllLiveHarnessSessions();
	});

	test("writes flow through the shared worktree across all three turns", async ({
		db,
		runnerDb,
	}) => {
		await requireHarnessAuthed("claude");
		await requireHarnessAuthed("codex");

		const claudeAgentId = "collab-real-claude-1";
		const codexAgentId = "collab-real-codex-1";
		const codex2AgentId = "collab-real-codex-2";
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
				name: "Codex Collab Agent",
				role: "builder",
				status: "active",
				createdAt: new Date().toISOString(),
			},
			{
				id: codex2AgentId,
				kind: "ai",
				name: "Codex Third Agent",
				role: "builder",
				status: "active",
				createdAt: new Date().toISOString(),
			},
		]);
		const pool = await createLocalAdapterPool();
		const baseDir = fs.mkdtempSync(path.join(os.tmpdir(), "collab-real-"));
		vi.stubEnv("HYPERIDLE_SPACES_DIR", baseDir);

		// Pre-seed spacePath so the provisioner uses the agentId-named dirs where
		// the space folder symlinks are set up below — avoids the name-based
		// collision-free path calculation landing on a different directory.
		await runnerDb.insert(agentRunConfig).values([
			{
				agentUserId: claudeAgentId,
				harnessType: "claude-code",
				modelId: claudeModel,
				spacePath: path.join(baseDir, claudeAgentId),
			},
			{
				agentUserId: codexAgentId,
				harnessType: "codex",
				modelId: codexModel,
				spacePath: path.join(baseDir, codexAgentId),
			},
			{
				agentUserId: codex2AgentId,
				harnessType: "codex",
				modelId: codexModel,
				spacePath: path.join(baseDir, codex2AgentId),
			},
		]);

		const repoDir = path.join(baseDir, "git-origin");
		fs.mkdirSync(repoDir, { recursive: true });
		initRepo(repoDir);

		// Space folder for each agent: a symlink to the shared git origin repo.
		for (const agentId of [claudeAgentId, codexAgentId, codex2AgentId]) {
			const spaceDir = path.join(baseDir, agentId);
			fs.mkdirSync(spaceDir, { recursive: true });
			fs.symlinkSync(repoDir, path.join(spaceDir, REPO_NAME));
		}

		const makePorts = () =>
			buildRunningHarnessPorts({
				assembleAgentContext: async () => ({ itemCount: 0, durationMs: 0, manifestPath: "" }),
				// assembledPrompt carries the conversation/transcript section Claude needs to act on.
				// Without it Claude receives "proceed" as its first stdin message and writes nothing.
				writeSandboxAgentsMd: (sandboxPath: string, assembledPrompt: string) => {
					fs.mkdirSync(sandboxPath, { recursive: true });
					const md = `${makeAgentsMd()}\n\n${assembledPrompt}`;
					fs.writeFileSync(path.join(sandboxPath, "AGENTS.md"), md);
					fs.writeFileSync(path.join(sandboxPath, "CLAUDE.md"), md);
					// provisionReturnHook is a no-op mock in test-fixtures; write the
					// settings.json the claude binary requires before it will start.
					const claudeDir = path.join(sandboxPath, ".claude");
					fs.mkdirSync(claudeDir, { recursive: true });
					if (!fs.existsSync(path.join(claudeDir, "settings.json"))) {
						fs.writeFileSync(path.join(claudeDir, "settings.json"), JSON.stringify({}));
					}
				},
			});

		const baseDeps: ProvisionSessionDeps = {
			db: runnerDb,
			eventBus: new EventBus(),
			adapterPool: pool,
			gitRunnerFactory: (repo: string) => createGitRunner(repo),
		};

		try {
			// ── Turn 1: claude (owner) writes step1 ───────────────────────────────
			const claudeParams: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: claudeAgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
				callingThreadId: undefined,
				transcript: [
					{
						role: "user",
						content: `Write exactly one file: ${REPO_NAME}/${STEP1_FILE}. The file must contain only this text: ${STEP1_TEXT} — no newline, nothing else. Write the file and stop.`,
					},
				],
				requestContext: {
					requestId: "collab-task-req-1",
					sourceKind: "task",
					sourceId: TASK_ID,
					sourceCorrelation: { taskId: TASK_ID, teamId: TEAM_ID, threadId: THREAD_ID },
				},
			};

			const claudeAdmitted = await createProvisioner(makePorts()).admit(baseDeps, claudeParams);
			await createProvisioner(makePorts()).run(baseDeps, claudeParams, claudeAdmitted);

			const [claudeSess1] = await runnerDb
				.select({
					id: sessions.id,
					sandboxSnapshot: sessions.sandboxSnapshot,
					harnessSessionId: sessions.harnessSessionId,
					state: sessions.state,
				})
				.from(sessions)
				.where(eq(sessions.agentId, claudeAgentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(claudeSess1?.state, "claude Turn 1 must complete").toBe("done");
			expect(
				claudeSess1?.sandboxSnapshot,
				"claude Turn 1 must record sandboxSnapshot",
			).toBeTruthy();
			expect(
				claudeSess1?.harnessSessionId,
				"claude Turn 1 must record harnessSessionId for resume",
			).toBeTruthy();

			if (!(claudeSess1?.sandboxSnapshot && claudeSess1?.harnessSessionId)) {
				throw new Error("claude Turn 1 session missing sandboxSnapshot or harnessSessionId");
			}
			const claudeSandbox = claudeSess1.sandboxSnapshot;
			const claudeHarnessSessionId = claudeSess1.harnessSessionId;
			const claudeSessionId = claudeSess1.id;

			const step1Path = path.join(claudeSandbox, REPO_NAME, STEP1_FILE);
			expect(
				fs.existsSync(step1Path),
				"claude must write collab-step1.txt in its repo worktree",
			).toBe(true);
			expect(
				fs.readFileSync(step1Path, "utf-8").trim(),
				"collab-step1.txt must contain STEP1_DONE",
			).toBe(STEP1_TEXT);

			// ── Turn 2: codex (non-owner) writes step2 through the symlink ─────────
			const codexParams: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: codexAgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
				callingThreadId: THREAD_ID,
				transcript: [
					{
						role: "user",
						content: `Write exactly one file: ${REPO_NAME}/${STEP2_FILE}. The file must contain only this text: ${STEP2_TEXT} — no newline, nothing else. Write the file and stop.`,
					},
				],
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

			const codexAdmitted = await createProvisioner(makePorts()).admit(baseDeps, codexParams);
			await createProvisioner(makePorts()).run(baseDeps, codexParams, codexAdmitted);

			const [codexSess] = await runnerDb
				.select({
					sandboxSnapshot: sessions.sandboxSnapshot,
					taskId: sessions.taskId,
					state: sessions.state,
				})
				.from(sessions)
				.where(eq(sessions.agentId, codexAgentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(codexSess?.state, "codex Turn 2 must complete").toBe("done");
			expect(codexSess?.taskId, "codex session row must carry taskId").toBe(TASK_ID);

			if (!codexSess?.sandboxSnapshot) {
				throw new Error("codex Turn 2 session missing sandboxSnapshot");
			}
			const codexSandbox = codexSess.sandboxSnapshot;
			const codexRepoMount = path.join(codexSandbox, REPO_NAME);

			// Core symlink assertion: codex's repo mount is a symlink targeting claude's worktree.
			const lstat = fs.lstatSync(codexRepoMount);
			expect(lstat.isSymbolicLink(), "codex repo mount must be a symlink to the owner's copy").toBe(
				true,
			);
			expect(
				fs.readlinkSync(codexRepoMount),
				"symlink must target claude's repo worktree path",
			).toBe(path.join(claudeSandbox, REPO_NAME));

			// step2 written by codex through the symlink is visible in claude's sandbox.
			const step2InClaude = path.join(claudeSandbox, REPO_NAME, STEP2_FILE);
			expect(
				fs.existsSync(step2InClaude),
				"collab-step2.txt must be visible in claude's sandbox via the shared mount",
			).toBe(true);
			expect(
				fs.readFileSync(step2InClaude, "utf-8").trim(),
				"collab-step2.txt must contain STEP2_DONE",
			).toBe(STEP2_TEXT);

			// ── Turn 3.5: third agent abort — verify owner lookup uses sourceKind="task" ─
			// codex2 is a second collaborator. Its repo mount must symlink to claude's
			// worktree, not codex1's, proving the sourceKind="task" fix is correct with
			// multiple collaborators present.
			const thirdAgentSymlinkTarget: { value?: string } = {};
			const codex2Params: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: codex2AgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
				callingThreadId: THREAD_ID,
				transcript: [{ role: "user", content: "noop" }],
				requestContext: {
					requestId: "collab-thread-req-2",
					sourceKind: "assistant",
					sourceId: "collab-msg-2",
					sourceCorrelation: {
						threadId: THREAD_ID,
						messageId: "collab-msg-2",
						userId: "user-1",
						agentId: codex2AgentId,
					},
				},
			};
			const codex2AbortDeps: ProvisionSessionDeps = {
				...baseDeps,
				onBeforeHarnessStart: (ctx) => {
					const mountPath = path.join(ctx.sandboxPath, REPO_NAME);
					try {
						thirdAgentSymlinkTarget.value = fs.readlinkSync(mountPath);
					} catch {
						// Not a symlink — leave undefined.
					}
					return "abort";
				},
			};
			const codex2Admitted = await createProvisioner(makePorts()).admit(
				codex2AbortDeps,
				codex2Params,
			);
			await createProvisioner(makePorts()).run(codex2AbortDeps, codex2Params, codex2Admitted);

			expect(
				thirdAgentSymlinkTarget.value,
				"third agent repo mount must symlink to claude's worktree (sourceKind=task owner lookup)",
			).toBe(path.join(claudeSandbox, REPO_NAME));

			// ── Turn 3: claude resumes from Turn 1 and writes step3 ───────────────
			const resumeRequest: BakedSessionResumeRequest = {
				decision: "message",
				note: `Write exactly one file: ${REPO_NAME}/${STEP3_FILE}. The file must contain only this text: ${STEP3_TEXT} — no newline, nothing else. Write the file and stop.`,
				sessionId: claudeSessionId,
				harnessSessionId: claudeHarnessSessionId,
				sandboxPath: claudeSandbox,
				threadId: THREAD_ID,
				agentId: claudeAgentId,
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
				taskId: TASK_ID,
			};

			const claudeResumeParams: ProvisionSessionParams = {
				taskId: TASK_ID,
				agentId: claudeAgentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
				callingThreadId: undefined,
				transcript: undefined,
				resume: resumeRequest,
				requestContext: {
					requestId: "collab-task-req-2",
					sourceKind: "task",
					sourceId: TASK_ID,
					sourceCorrelation: { taskId: TASK_ID, teamId: TEAM_ID, threadId: THREAD_ID },
				},
			};

			const claudeAdmitted2 = await createProvisioner(makePorts()).admit(
				baseDeps,
				claudeResumeParams,
			);
			await createProvisioner(makePorts()).run(baseDeps, claudeResumeParams, claudeAdmitted2);

			const [claudeSess2] = await runnerDb
				.select({
					sandboxSnapshot: sessions.sandboxSnapshot,
					harnessSessionId: sessions.harnessSessionId,
					state: sessions.state,
				})
				.from(sessions)
				.where(eq(sessions.agentId, claudeAgentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(claudeSess2?.state, "claude Turn 3 must complete").toBe("done");
			expect(
				claudeSess2?.harnessSessionId,
				"claude Turn 3 session resumes from Turn 1 harnessSessionId",
			).toBe(claudeHarnessSessionId);

			const step3Path = path.join(claudeSandbox, REPO_NAME, STEP3_FILE);
			expect(
				fs.existsSync(step3Path),
				"claude Turn 3 must write collab-step3.txt in the shared worktree",
			).toBe(true);
			expect(
				fs.readFileSync(step3Path, "utf-8").trim(),
				"collab-step3.txt must contain STEP3_DONE",
			).toBe(STEP3_TEXT);
		} finally {
			vi.unstubAllEnvs();
			try {
				fs.rmSync(baseDir, { recursive: true, force: true });
			} catch {
				// Ignore cleanup errors — test result is not affected.
			}
		}
	}, 600_000);
});

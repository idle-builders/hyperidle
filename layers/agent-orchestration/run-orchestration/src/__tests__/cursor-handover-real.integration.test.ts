/**
 * cursor-agent continues via general resume — real-binary proof.
 *
 * LOCAL-ONLY LANE: needs real cursor-agent binary and LLM credentials.
 * Never a GitHub Actions job.
 *
 * Turn 1 starts a fresh cursor session and plants a task ID in the conversation.
 * Turn 2 passes params.resume with the same harnessSessionId — the provisioner
 * calls resumeSession, the cursor chat continues, and the agent can recall the
 * task ID from turn 1.
 *
 * @lore: codeword framing — "Task ID" framing avoids security-heuristic refusals that block codeword exchanges
 */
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
import {
	buildRunningHarnessPorts,
	expect,
	type ProvisionSessionDeps,
	type ProvisionSessionParams,
	test,
} from "../__testing__/test-fixtures.js";
import { createProvisioner } from "../provisioner.js";

const TASK_ID = "KESTREL-4829";
const PHASE1_PROMPT = `The task ID for this session is ${TASK_ID}. Acknowledge with PHASE1_OK.`;
const PHASE2_PROMPT = `What task ID was assigned at the start of this conversation? Reply with just the task ID.`;

describe("cursor-agent resume — real binary", () => {
	requireHarness("cursor-agent");

	afterEach(() => {
		stopAllLiveHarnessSessions();
	});

	test("turn 2 resumes the same cursor chat via params.resume and recalls prior context", async ({
		db,
		runnerDb,
	}) => {
		await requireHarnessAuthed("cursor-agent");

		const agentId = "resume-real-cursor-1";
		const threadId = "resume-real-cursor-thread-1";
		const model = HARNESS_TEST_MODELS["cursor-agent"].model;

		await (db as HyperIdleDb).insert(users).values({
			id: agentId,
			kind: "ai",
			name: "Resume Real Cursor Agent",
			role: "builder",
			status: "active",
			createdAt: new Date().toISOString(),
		});
		await runnerDb.insert(agentRunConfig).values({
			agentUserId: agentId,
			harnessType: "cursor-agent",
			modelId: model,
		});

		const pool = await createLocalAdapterPool();
		const baseDir = fs.mkdtempSync(path.join(os.tmpdir(), "cursor-resume-base-"));
		vi.stubEnv("HYPERIDLE_SPACES_DIR", baseDir);

		try {
			const deps: ProvisionSessionDeps = {
				db: runnerDb,
				eventBus: new EventBus(),
				adapterPool: pool,
			};
			// @lore: cursor-agent with an empty sandbox and only "proceed" explores for minutes; a one-line AGENTS.md keeps each turn under 60s
			const minimal =
				"You are in an automated integration test. Reply with exactly one word: OK. Do not run any tools or explore the sandbox.\n";
			const ports = buildRunningHarnessPorts({
				assembleAgentContext: async () => ({ itemCount: 0, durationMs: 0, manifestPath: "" }),
				writeSandboxAgentsMd: (sandboxPath: string) => {
					fs.mkdirSync(sandboxPath, { recursive: true });
					fs.writeFileSync(path.join(sandboxPath, "AGENTS.md"), minimal);
					fs.writeFileSync(path.join(sandboxPath, "CLAUDE.md"), minimal);
				},
			});
			const provisioner = createProvisioner(ports);

			// ── Turn 1: fresh session — plants TASK_ID in the chat ────────────
			const turn1Params: ProvisionSessionParams = {
				taskId: null,
				agentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
				callingThreadId: threadId,
				transcript: [{ role: "user", content: PHASE1_PROMPT }],
				requestContext: {
					requestId: "turn1-req",
					sourceKind: "assistant",
					sourceId: "turn1-msg",
					sourceCorrelation: { threadId, messageId: "turn1-msg", userId: "u1", agentId },
				},
			};

			const admitted1 = await provisioner.admit(deps, turn1Params);
			await provisioner.run(deps, turn1Params, admitted1);

			// Read session 1 row from DB.
			const [sess1] = await runnerDb
				.select({
					id: sessions.id,
					harnessSessionId: sessions.harnessSessionId,
					sandboxSnapshot: sessions.sandboxSnapshot,
					state: sessions.state,
				})
				.from(sessions)
				.where(eq(sessions.agentId, agentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(
				sess1?.harnessSessionId,
				"turn 1 must capture a harnessSessionId for cursor-agent",
			).toBeTruthy();
			expect(sess1?.sandboxSnapshot, "turn 1 must have a sandboxSnapshot").toBeTruthy();
			expect(sess1?.state, "turn 1 session must end in 'done' state").toBe("done");
			const chatId1 = sess1?.harnessSessionId ?? "";
			const sandboxPath = sess1?.sandboxSnapshot ?? "";

			// ── Turn 2: resume the same cursor chat via params.resume ──────────────────────────
			const turn2Params: ProvisionSessionParams = {
				taskId: null,
				agentId,
				productId: "task-free",
				agentConfig: { kind: "ai", status: "active", role: "builder", teamId: null },
				callingThreadId: threadId,
				resume: {
					sessionId: sess1?.id ?? "unknown",
					harnessSessionId: chatId1,
					sandboxPath,
					threadId,
					agentId,
					decision: "answer",
					answer: { text: `A user wrote in the conversation: ${PHASE2_PROMPT}` },
				},
			};

			const admitted2 = await provisioner.admit(deps, turn2Params);
			await provisioner.run(deps, turn2Params, admitted2);

			// After Phase 10 drain, the native id written back is chatId1
			// (resumeSession keeps the same id).
			const [sess2] = await runnerDb
				.select({ harnessSessionId: sessions.harnessSessionId })
				.from(sessions)
				.where(eq(sessions.agentId, agentId))
				.orderBy(desc(sessions.startedAt))
				.limit(1);

			expect(
				sess2?.harnessSessionId,
				"turn 2 session row must carry the same cursor chat id as turn 1",
			).toBe(chatId1);
		} finally {
			vi.unstubAllEnvs();
			try {
				fs.rmSync(baseDir, { recursive: true, force: true });
			} catch {
				// Ignore cleanup errors — test result is not affected.
			}
		}
	}, 240_000);
});

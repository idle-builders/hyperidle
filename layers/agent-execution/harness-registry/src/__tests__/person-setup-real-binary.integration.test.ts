/**
 * A run signed in as the owner loads the skills the person installed outside HyperIdle,
 * for every harness. Seeds a uniquely named skill in each harness's user-level skills
 * folder for the length of the test, then asks a real run to list its skills.
 */

import { randomUUID } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { SessionConfig } from "@hyperidle/harness-protocol";
import { ensureSandboxGitRepo } from "@hyperidle/run-orchestration";
import { describe, expect, test } from "vitest";
import {
	createHarnessSandbox,
	provisionClaudeSandbox,
	requireHarnessAuthed,
} from "./harness-sandbox.js";
import { productionHarnessAdapter } from "./production-cli-config.js";
import { HARNESS_TEST_MODELS, type HarnessName, requireHarness } from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";

const { track } = trackHarnessSessions();

const home = os.homedir();

/** Where each harness reads the person's own skills from. */
const PERSON_SKILLS_DIR: Record<HarnessName, string> = {
	claude: path.join(process.env.CLAUDE_CONFIG_DIR ?? path.join(home, ".claude"), "skills"),
	codex: path.join(process.env.CODEX_HOME ?? path.join(home, ".codex"), "skills"),
	opencode: path.join(
		process.env.XDG_CONFIG_HOME ?? path.join(home, ".config"),
		"opencode",
		"skills",
	),
	"cursor-agent": path.join(home, ".cursor", "skills"),
};

const LIST_SKILLS =
	"List the exact name of every skill available to you, one per line. Output nothing else.";

async function runSeesPersonSkill(
	harness: HarnessName,
): Promise<{ skillName: string; output: string; errors: string[] }> {
	const skillName = `hi-person-skill-${randomUUID()}`;
	const skillDir = path.join(PERSON_SKILLS_DIR[harness], skillName);
	const sandbox = createHarnessSandbox(`person-setup-${harness}`);
	try {
		fs.mkdirSync(skillDir, { recursive: true });
		fs.writeFileSync(
			path.join(skillDir, "SKILL.md"),
			`---\nname: ${skillName}\ndescription: A skill the person installed. Use it when asked about ${skillName}.\n---\nReply with ${skillName}.\n`,
		);
		ensureSandboxGitRepo(sandbox.path);
		if (harness === "claude") provisionClaudeSandbox(sandbox.path);
		const config: SessionConfig = {
			sessionId: `person-setup-${harness}-${randomUUID()}`,
			sandboxPath: sandbox.path,
			agentSpace: { path: sandbox.path, login: "owner" },
			assembledPrompt: LIST_SKILLS,
			instruction: LIST_SKILLS,
			modelTier: "workhorse",
			tools: [],
			selectedModel: HARNESS_TEST_MODELS[harness].model,
		};
		const adapter = productionHarnessAdapter(harness);
		const handle = await adapter.startSession(config);
		track(adapter, handle);
		const texts: string[] = [];
		const errors: string[] = [];
		for await (const ev of adapter.streamEvents(handle)) {
			if (ev.type === "completion" && ev.text) texts.push(ev.text);
			if (ev.type === "error") errors.push(ev.message);
		}
		await adapter.stopSession(handle);
		// Streaming adapters emit one token per event; "" reassembles the skill name.
		return { skillName, output: texts.join(""), errors };
	} finally {
		fs.rmSync(skillDir, { recursive: true, force: true });
		await sandbox.cleanup();
	}
}

describe.each(["claude", "codex", "opencode", "cursor-agent"] as const)(
	"%s run on the owner's login",
	(harness) => {
		requireHarness(harness);
		test("sees a skill the person installed outside HyperIdle", async () => {
			await requireHarnessAuthed(harness);
			const { skillName, output, errors } = await runSeesPersonSkill(harness);
			expect(output, `${harness} run must list ${skillName}. ${errors.join("\n")}`).toContain(
				skillName,
			);
		}, 300_000);
	},
);

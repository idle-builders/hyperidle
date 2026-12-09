/**
 * Capability item materialisation writes skill/rule/agent_file items to the
 * correct sandbox locations.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createContextAssembler } from "../context.js";

const assembler = createContextAssembler({
	filesystems: {
		startWatcher: () => ({ stop: () => {} }),
	},
});

function makeBundle(
	agentId: string,
	knowledge: Array<{
		id: string;
		title: string;
		body: string;
		format?: string;
		version?: number;
		slot?: string;
		agentBindingId?: string | null;
	}>,
) {
	return {
		kind: "task" as const,
		task: {
			id: "t-ba9b",
			title: "Test",
			description: null,
			state: "in_progress",
			doneWhen: [],
			reasons: [],
		},
		ancestors: [],
		agent: { id: agentId, name: "Tester", role: "builder" },
		team: { id: "team-probe", name: "Test Team" },
		documents: knowledge.map((k) => ({
			id: k.id,
			title: k.title,
			body: k.body,
			format: k.format ?? "markdown",
			version: k.version ?? 1,
			parentChain: [],
			scopeKind: "factory",
			slot: k.slot ?? "ordinary",
			agentBindingId: k.agentBindingId ?? null,
		})),
		handoverNotes: null,
	};
}

let sandboxPath: string;

beforeEach(() => {
	sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "probe-test-"));
});

afterEach(() => {
	fs.rmSync(sandboxPath, { recursive: true, force: true });
});

describe("skill items materialise to harness skill dirs", () => {
	it("writes SKILL.md to .claude/skills/<dirName>/SKILL.md", async () => {
		const bundle = makeBundle("agent-1", [
			{ id: "skill-1", title: "write-tests", body: "# Write Tests\nDo TDD.", slot: "skill" },
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-1",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		const skillPath = path.join(sandboxPath, ".claude/skills/write-tests/SKILL.md");
		expect(fs.existsSync(skillPath)).toBe(true);
		expect(fs.readFileSync(skillPath, "utf-8")).toBe("# Write Tests\nDo TDD.");
	});

	it("writes SKILL.md to .agents/skills/ (for codex and cursor-agent)", async () => {
		// .agents/skills covers codex (only dir it reads) and cursor-agent.
		// .opencode/skills is omitted — opencode also reads .claude/skills.
		// .codex-home/skills is dead — nothing reads it.
		const bundle = makeBundle("agent-1", [
			{ id: "skill-2", title: "my-skill", body: "Body.", slot: "skill" },
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-2",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		expect(fs.existsSync(path.join(sandboxPath, ".agents/skills/my-skill/SKILL.md"))).toBe(true);
		// .opencode/skills and .codex-home/skills must NOT be written (dead paths).
		expect(fs.existsSync(path.join(sandboxPath, ".opencode/skills/my-skill/SKILL.md"))).toBe(false);
		expect(fs.existsSync(path.join(sandboxPath, ".codex-home/skills/my-skill/SKILL.md"))).toBe(
			false,
		);
	});

	it("skills do NOT appear in knowledge/ or context/", async () => {
		const bundle = makeBundle("agent-1", [
			{ id: "skill-3", title: "plan", body: "Planning skill.", slot: "skill" },
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-3",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		// skill must NOT be written to context/factory
		const factoryDir = path.join(sandboxPath, "context/factory");
		const factoryFiles = fs.existsSync(factoryDir) ? fs.readdirSync(factoryDir) : [];
		expect(factoryFiles).toHaveLength(0);
	});
});

describe("rule items materialise to knowledge/rules/", () => {
	it("writes rule body as a markdown file under knowledge/rules/", async () => {
		const bundle = makeBundle("agent-1", [
			{ id: "rule-1", title: "no-console", body: "Never use console.log.", slot: "rule" },
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-4",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		const rulesDir = path.join(sandboxPath, "knowledge/rules");
		expect(fs.existsSync(rulesDir)).toBe(true);
		const files = fs.readdirSync(rulesDir);
		expect(files.length).toBeGreaterThan(0);
		const ruleFile = files.find((f) => f.includes("no-console") || f.includes("no_console"));
		expect(ruleFile).toBeDefined();
		expect(fs.readFileSync(path.join(rulesDir, ruleFile!), "utf-8")).toBe("Never use console.log.");
	});
});

describe("agent_file items are bound to a specific agent", () => {
	it("does not re-materialise the bound agent's own identity", async () => {
		const bundle = makeBundle("agent-alpha", [
			{
				id: "af-1",
				title: "agent-alpha-instructions",
				body: "Special instructions for alpha.",
				slot: "agent_file",
				agentBindingId: "agent-alpha",
			},
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-5",
			taskId: "t-probe",
			agentId: "agent-alpha",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		expect(fs.readdirSync(path.join(sandboxPath, "knowledge/people"))).toEqual([]);
	});

	it("writes another person's agent_file to knowledge/people/", async () => {
		const bundle = makeBundle("agent-beta", [
			{
				id: "af-1",
				title: "About Alice",
				body: "Alice prefers async communication.",
				slot: "agent_file",
				agentBindingId: "agent-alpha",
			},
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-6",
			taskId: "t-probe",
			agentId: "agent-beta",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		// Must appear in knowledge/people/, not in knowledge/rules
		const peopleDir = path.join(sandboxPath, "knowledge/people");
		expect(fs.existsSync(peopleDir)).toBe(true);
		const peopleFiles = fs.readdirSync(peopleDir);
		expect(peopleFiles.length).toBeGreaterThan(0);
		const aboutFile = peopleFiles.find(
			(f) => f.includes("About_Alice") || f.includes("About Alice"),
		);
		expect(aboutFile).toBeDefined();
		expect(fs.readFileSync(path.join(peopleDir, aboutFile!), "utf-8")).toBe(
			"Alice prefers async communication.",
		);

		const rulesDir = path.join(sandboxPath, "knowledge/rules");
		const rulesFiles = fs.existsSync(rulesDir) ? fs.readdirSync(rulesDir) : [];
		expect(rulesFiles).toHaveLength(0);
	});

	it("gives same-name About files distinct writeback suffixes", async () => {
		const about = (person: string, body: string) => ({
			id: `doc_af_${person}`,
			title: "About Sam Lee",
			body,
			slot: "agent_file" as const,
			agentBindingId: person,
		});
		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-6b",
			taskId: "t-probe",
			agentId: "agent-beta",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: makeBundle("agent-beta", [
				about("b9bbd583-1111-4000-8000-000000000001", "first Sam"),
				about("c4e01a72-2222-4000-8000-000000000002", "second Sam"),
				about("b9bbd583-1111-4000-8000-000000000003", "same UUID prefix"),
				about("sam-4", "custom person ID"),
			]),
		});

		const peopleDir = path.join(sandboxPath, "knowledge/people");
		const files = fs.readdirSync(peopleDir).sort();
		expect(files).toHaveLength(4);
		expect(files).toContain("About_Sam_Lee_b9bbd583.md");
		expect(files).toContain("About_Sam_Lee_c4e01a72.md");
		expect(files.every((file) => /^About_Sam_Lee_[A-Za-z0-9]{8}\.md$/.test(file))).toBe(true);
		expect(
			files.map((file) => fs.readFileSync(path.join(peopleDir, file), "utf-8")).sort(),
		).toEqual(["custom person ID", "first Sam", "same UUID prefix", "second Sam"]);
	});

	// An unbound agent_file cannot exist (`doc_agent_file_parent_ck` forbids
	// the row); the writer skips an agent_file without a binding, never
	// materialising one into knowledge/rules regardless of its binding.
	it("does not materialise an agent_file with no binding", async () => {
		const bundle = makeBundle("any-agent", [
			{
				id: "af-2",
				title: "universal-guide",
				body: "Applies to all agents.",
				slot: "agent_file",
				agentBindingId: null,
			},
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-7",
			taskId: "t-probe",
			agentId: "any-agent",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		const rulesDir = path.join(sandboxPath, "knowledge/rules");
		const files = fs.existsSync(rulesDir) ? fs.readdirSync(rulesDir) : [];
		expect(files).toHaveLength(0);
	});
});

describe("a prompt item never reaches the sandbox", () => {
	// Guard 2 (context.ts): the writer itself refuses a prompt, independent of
	// whatever the assembler does or does not include. This test hands a
	// prompt item straight to the writer — no assembler involved — so it goes
	// red on its own if the guard is removed, and cannot be hidden by guard 1
	// (the assembler-side filters) working correctly.
	it("writes no file and no manifest entry for a slot:'prompt' item", async () => {
		const bundle = makeBundle("agent-1", [
			{
				id: "prompt-1",
				title: "Routine — prompt",
				body: "Sweep the stale items.",
				slot: "prompt",
			},
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-prompt-1",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		// Nowhere: not a skill dir, not knowledge/rules, not context/factory
		// (the route an ordinary item would take).
		const knowledgeDir = path.join(sandboxPath, "knowledge");
		const walkFiles = (dir: string): string[] => {
			if (!fs.existsSync(dir)) return [];
			return fs
				.readdirSync(dir, { recursive: true, withFileTypes: true } as never)
				.flatMap((entry: unknown) => {
					const e = entry as { isFile(): boolean; name: string; parentPath?: string };
					return e.isFile() ? [e.name] : [];
				});
		};
		expect(walkFiles(knowledgeDir)).toEqual([]);
		expect(fs.existsSync(path.join(sandboxPath, ".claude/skills"))).toBe(false);
		const contextFactory = path.join(sandboxPath, "context/factory");
		const contextFiles = fs.existsSync(contextFactory) ? fs.readdirSync(contextFactory) : [];
		expect(contextFiles).toEqual([]);

		const manifest = JSON.parse(
			fs.readFileSync(path.join(sandboxPath, ".fabric/manifest.json"), "utf-8"),
		) as { items: Record<string, unknown> };
		expect(manifest.items).not.toHaveProperty("prompt-1");
		expect(Object.keys(manifest.items)).toHaveLength(0);
	});
});

describe("About files for a run", () => {
	it.each(["thread", "task", "subscription"] as const)(
		"tells a %s run to read the About files it received before working",
		async (kind) => {
			const robinAbout = "Always sign files with -- R";
			const samAbout = "Use short paragraphs.";
			const taskBundle = makeBundle("agent-claude", [
				{
					id: "robin123",
					title: "About Robin",
					body: robinAbout,
					slot: "agent_file",
					agentBindingId: "user-robin",
				},
				{
					id: "sam12345",
					title: "About Sam",
					body: samAbout,
					slot: "agent_file",
					agentBindingId: "user-sam",
				},
				{
					id: "claude12",
					title: "About Claude",
					body: "My own identity.",
					slot: "agent_file",
					agentBindingId: "agent-claude",
				},
			]);
			const documents = taskBundle.documents;
			const bundles = {
				task: taskBundle,
				thread: { kind: "thread", documents },
				subscription: {
					kind: "subscription",
					subscription: { id: "sub-1", event: null, schedule: "daily" },
					prompt: null,
					change: null,
					agent: taskBundle.agent,
					team: taskBundle.team,
					documents,
				},
			} as const;

			const result = await assembler.assembleAgentContext({
				sandboxPath,
				sessionId: "session-about",
				taskId: kind === "task" ? taskBundle.task.id : null,
				agentId: taskBundle.agent.id,
				teamId: taskBundle.team.id,
				taskFree: kind === "subscription",
				sourceKind: kind === "thread" ? "assistant" : kind,
				sourceId: "source-1",
				sourceCorrelation: null,
				contextBundle: bundles[kind],
			});

			expect(result.peopleInstructions).toMatch(/read .* first/i);
			const files = [...(result.peopleInstructions ?? "").matchAll(/`knowledge\/people\/[^`]+`/g)];
			expect(
				files.map(([file]) => fs.readFileSync(path.join(sandboxPath, file.slice(1, -1)), "utf8")),
			).toEqual([robinAbout, samAbout]);
		},
	);
});

describe("ordinary items are unaffected", () => {
	it("ordinary item materialises into knowledge/", async () => {
		const bundle = makeBundle("agent-1", [
			{
				id: "ord-1",
				title: "Factory Guideline",
				body: "A factory-wide rule.",
				slot: "ordinary",
			},
		]);

		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "session-8",
			taskId: "t-probe",
			agentId: "agent-1",
			teamId: "team-probe",
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
			contextBundle: bundle,
		});

		const knowledgeDir = path.join(sandboxPath, "knowledge");
		expect(fs.existsSync(knowledgeDir)).toBe(true);
		const files = fs.readdirSync(knowledgeDir);
		expect(files.length).toBeGreaterThan(0);
	});
});

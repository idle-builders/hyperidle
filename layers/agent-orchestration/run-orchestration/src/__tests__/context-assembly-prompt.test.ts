import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { BakedContextBundle, DoneWhenLine, Reason } from "@hyperidle/domain-model";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createContextAssembler } from "../context.js";

/**
 * `assemblePrompt` is pure: token counting is a local `approxTokenCount`, no `knowledge` port —
 * `ContextAssemblyPorts` is just `filesystems`, unused by any function this file exercises.
 */
const assembler = createContextAssembler({
	filesystems: {
		startWatcher: () => ({ stop: () => {} }),
	},
});

function sessionContext() {
	return {
		task: {
			id: "t1",
			title: "Ship the thing",
			description: "Do the work",
			state: "in_progress",
			doneWhen: [] as DoneWhenLine[],
			reasons: [] as Reason[],
		},
		ancestors: [
			{
				id: "b1",
				title: "Root goal",
				description: "Ship it fast",
				doneWhen: [
					{
						id: "dw-b1",
						what: "It ships",
						by: "check" as const,
						state: "open" as const,
						how: null,
					},
				],
			},
		],
		agent: { id: "a1", name: "Ada", role: "builder" },
		team: { id: "team1", name: "Alpha" },
	};
}

describe("stripFrontmatter", () => {
	it("removes leading YAML frontmatter", () => {
		const content = "---\ntitle: X\n---\nBody text";
		expect(assembler.stripFrontmatter(content)).toBe("Body text");
	});

	it("leaves content without frontmatter unchanged", () => {
		expect(assembler.stripFrontmatter("Just body")).toBe("Just body");
	});
});

describe("substituteTemplateVars", () => {
	it("substitutes known keys and leaves unknown keys as literal placeholders", () => {
		const result = assembler.substituteTemplateVars("Hello {{name}}, welcome to {{missing}}", {
			name: "Ada",
		});
		expect(result).toBe("Hello Ada, welcome to {{missing}}");
	});
});

describe("buildTemplateVariables", () => {
	it("maps team name to product", () => {
		const vars = assembler.buildTemplateVariables(sessionContext());
		expect(vars.product).toBe("Alpha");
	});
});

describe("buildTaskSection: decisions and assumptions", () => {
	it("asks the agent to record its decisions and assumptions even before it has any", async () => {
		const result = await assembler.assemblePrompt({
			systemPromptText: "",
			context: sessionContext(),
			tools: [],
			sandboxPath: "/tmp/unused",
		});
		expect(result.assembledPrompt).toContain(
			"Record the decisions you make and the assumptions you rely on",
		);
	});
});

describe("buildTaskSection: doneWhen source priority", () => {
	it("uses task own doneWhen lines when present, ignoring ancestor", async () => {
		const base = sessionContext();
		const ctx = {
			...base,
			task: {
				...base.task,
				doneWhen: [
					{
						id: "dw-t1",
						what: "Task-own condition",
						by: "check" as const,
						state: "open" as const,
						how: null,
					},
				],
			},
		};
		const result = await assembler.assemblePrompt({
			systemPromptText: "",
			context: ctx,
			tools: [],
			sandboxPath: "/tmp/unused",
		});
		expect(result.assembledPrompt).toContain("Task-own condition");
		// Ancestor's doneWhen must NOT override the task's own.
		expect(result.assembledPrompt).not.toContain("It ships");
	});

	it("falls back to root ancestor doneWhen when task has none", async () => {
		const result = await assembler.assemblePrompt({
			systemPromptText: "",
			context: sessionContext(),
			tools: [],
			sandboxPath: "/tmp/unused",
		});
		expect(result.assembledPrompt).toContain("It ships");
	});
});

describe("assemblePrompt", () => {
	it("composes identity, task, tools, and workspace sections", async () => {
		const result = await assembler.assemblePrompt({
			systemPromptText: "You are a builder agent.",
			context: sessionContext(),
			tools: [{ name: "write_memory", description: "Persist a document" }],
			sandboxPath: "/tmp/unused",
		});

		expect(result.assembledPrompt).toContain("## Identity");
		expect(result.assembledPrompt).toContain("You are a builder agent.");
		expect(result.assembledPrompt).toContain("**Title:** Ship the thing");
		expect(result.assembledPrompt).toContain("write_memory");
		expect(result.assembledPrompt).toContain("## Workspace");
		expect(result.personaToolsTokens).toBeGreaterThan(0);
	});

	it("omits the Identity section when systemPromptText is empty", async () => {
		const result = await assembler.assemblePrompt({
			systemPromptText: "",
			context: sessionContext(),
			tools: [],
			sandboxPath: "/tmp/unused",
		});

		expect(result.assembledPrompt).not.toContain("## Identity");
		expect(result.assembledPrompt).toContain("No tools available for this session.");
	});

	it("truncates the persona when persona + tools exceed the token budget", async () => {
		const hugePersona = `# Persona\n\n${"word ".repeat(5000)}`;
		const result = await assembler.assemblePrompt({
			systemPromptText: hugePersona,
			context: sessionContext(),
			tools: [],
			sandboxPath: "/tmp/unused",
		});

		expect(result.assembledPrompt).toContain("(Persona truncated to fit token budget.)");
		expect(result.personaToolsTokens).toBeLessThan(5000);
	});
});

// Every session goes through the generic `assembleTaskFreePrompt` path,
// whose `## Conversation` section is covered by
// `generic-transcript-prompt-assembly.integration.test.ts`.

describe("writeSandboxAgentsMd", () => {
	let sandboxPath: string;

	beforeEach(() => {
		sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "context-assembly-prompt-test-"));
	});

	afterEach(() => {
		fs.rmSync(sandboxPath, { recursive: true, force: true });
	});

	it("dual-writes identical content to AGENTS.md and CLAUDE.md", () => {
		assembler.writeSandboxAgentsMd(sandboxPath, "# Session Instructions");

		for (const filename of ["AGENTS.md", "CLAUDE.md"]) {
			const written = fs.readFileSync(path.join(sandboxPath, filename), "utf8");
			expect(written).toBe("# Session Instructions");
		}
	});
});

describe("assembleAgentContext: previous session notes", () => {
	let sandboxPath: string;

	const minimalBundle: BakedContextBundle = {
		kind: "task",
		handoverNotes: null,
		task: {
			id: "t1",
			title: "Ship it",
			description: null,
			state: "in_progress",
			doneWhen: [],
			reasons: [],
		},
		ancestors: [],
		agent: { id: "a1", name: "Ada", role: "builder" },
		team: { id: "team1", name: "Alpha" },
		documents: [],
	};

	beforeEach(() => {
		sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "context-notes-test-"));
	});

	afterEach(() => {
		fs.rmSync(sandboxPath, { recursive: true, force: true });
	});

	it("writes previousSessionNotes into task-notes.md", async () => {
		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "s1",
			taskId: "t1",
			agentId: "a1",
			teamId: "team1",
			taskFree: false,
			sourceKind: "task",
			sourceId: "src1",
			sourceCorrelation: null,
			contextBundle: minimalBundle,
			previousSessionNotes: "Notes from last time",
		});

		const written = fs.readFileSync(path.join(sandboxPath, "work/task-notes.md"), "utf8");
		expect(written).toBe("Notes from last time");
	});

	it("writes empty task-notes.md when previousSessionNotes is absent", async () => {
		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "s1",
			taskId: "t1",
			agentId: "a1",
			teamId: "team1",
			taskFree: false,
			sourceKind: "task",
			sourceId: "src1",
			sourceCorrelation: null,
			contextBundle: minimalBundle,
		});

		const written = fs.readFileSync(path.join(sandboxPath, "work/task-notes.md"), "utf8");
		expect(written).toBe("");
	});

	it("keeps the notes already in the folder when none are given", async () => {
		fs.mkdirSync(path.join(sandboxPath, "work"), { recursive: true });
		const notesPath = path.join(sandboxPath, "work/task-notes.md");
		const writtenAt = new Date("2026-01-01T00:00:00Z");
		fs.writeFileSync(notesPath, "Written last session");
		fs.utimesSync(notesPath, writtenAt, writtenAt);
		await assembler.assembleAgentContext({
			sandboxPath,
			sessionId: "s2",
			taskId: "t1",
			agentId: "a1",
			teamId: "team1",
			taskFree: false,
			sourceKind: "task",
			sourceId: "src1",
			sourceCorrelation: null,
			contextBundle: minimalBundle,
		});

		expect(fs.readFileSync(notesPath, "utf8")).toBe("Written last session");
		expect(fs.statSync(notesPath).mtime).toEqual(writtenAt);
	});
});

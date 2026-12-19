import type { WorkflowStepView } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import { loopWords, startsWords, stepsLine } from "./workflow-page";

const step = (id: string, s: Partial<WorkflowStepView> = {}): WorkflowStepView => ({
	id,
	who: { type: "program", program: "claude" },
	event: null,
	filter: null,
	schedule: null,
	nextRunAt: null,
	prompt: "",
	documentId: null,
	...s,
});

const SHIP = [
	step("build", { event: "task.changed", filter: { step: "check", state: "killed" } }),
	step("check", {
		who: { type: "program", program: "codex" },
		event: "task.changed",
		filter: { step: "build", state: "done" },
	}),
	step("look", {
		who: { type: "person", userId: "u-finn" },
		event: "task.changed",
		filter: { step: "check", state: "done" },
	}),
];

describe("a workflow's steps in words", () => {
	test("a loop shows on the later step a trigger points back from; forward chains show nothing", () => {
		expect(SHIP.map((_, i) => loopWords(SHIP, i))).toEqual(["", "Back to 1 when stopped", ""]);
	});

	test("a step's trigger reads as when it starts", () => {
		expect(SHIP.map((s) => startsWords(s, SHIP))).toEqual([
			"When step 2 is stopped",
			"When step 1 is done",
			"When step 2 is done",
		]);
		expect(startsWords(step("x"), SHIP)).toBe("By hand");
	});

	test("a list shows who does each step in one line", () => {
		expect(stepsLine(SHIP, new Map([["u-finn", "Finn"]]))).toBe("Claude → Codex → Finn");
	});
});

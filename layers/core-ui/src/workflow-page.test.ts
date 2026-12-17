import type { Step } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import { loopWords, stepStates, stepsLine } from "./workflow-page";

const NAMES = new Map([
	["u-finn", "Finn"],
	["a-deploy", "Deployer"],
]);
const SHIP: Step[] = [
	{ who: { type: "program", program: "claude" } },
	{ who: { type: "program", program: "codex" }, review: true },
	{ who: { type: "person", userId: "u-finn" }, review: true, rounds: 3 },
	{ who: { type: "agent", agentId: "a-deploy" } },
];

describe("workflow steps in words", () => {
	test("each review row says where it goes back to and when; work rows say nothing", () => {
		expect([0, 1, 2, 3].map((i) => loopWords(SHIP, i, i === 2 ? "Finn" : "Codex"))).toEqual([
			"",
			"Back to 1 until it passes · up to 5 times",
			"Back to 1 if Finn asks for changes",
			"",
		]);
	});

	test("a list shows the steps in one line, reviews marked", () => {
		expect(stepsLine(SHIP, NAMES)).toBe("Claude → Codex reviews → Finn reviews → Deployer");
	});

	test.each([
		[
			"working the first step",
			{ workflowStep: 0, workflowRound: 0, state: "in_progress", paused: null },
			["now:Working now", "later:", "later:", "later:"],
		],
		[
			"second review round",
			{ workflowStep: 1, workflowRound: 1, state: "review", paused: null },
			["done:Done", "now:Reviewing now · round 2 of 5", "later:", "later:"],
		],
		[
			"review sent back past its cap",
			{ workflowStep: 1, workflowRound: 5, state: "review", paused: null },
			["done:Done", "now:Sent back too often · a person decides", "later:", "later:"],
		],
		[
			"waiting for the next review card",
			{ workflowStep: 2, workflowRound: 1, state: "in_progress", paused: null },
			["done:Done", "done:Done", "now:Waiting for the work to be sent for review", "later:"],
		],
		[
			"stopped at the first review",
			{ workflowStep: 1, workflowRound: 0, state: "killed", paused: null },
			["done:Done", "now:Stopped here", "later:", "later:"],
		],
		[
			"waiting on a person's review",
			{ workflowStep: 2, workflowRound: 0, state: "review", paused: null },
			["done:Done", "done:Done", "now:Reviewing now", "later:"],
		],
		[
			"on hold by request",
			{ workflowStep: 3, workflowRound: 0, state: "in_progress", paused: "hold" },
			["done:Done", "done:Done", "done:Done", "now:On hold"],
		],
		[
			"stopped by request",
			{ workflowStep: 3, workflowRound: 0, state: "in_progress", paused: "stopped" },
			["done:Done", "done:Done", "done:Done", "now:Stopped here"],
		],
		[
			"next worker waits on a dependency",
			{ workflowStep: 3, workflowRound: 0, state: "hold", paused: null },
			["done:Done", "done:Done", "done:Done", "now:Waiting on what it needs first"],
		],
		[
			"finished",
			{ workflowStep: 3, workflowRound: 0, state: "done", paused: null },
			["done:Done", "done:Done", "done:Done", "done:Done"],
		],
	] as const)("a task %s shows each step's place", (_, task, rows) => {
		expect(stepStates(SHIP, task).map((s) => `${s.state}:${s.end}`)).toEqual(rows);
	});
});

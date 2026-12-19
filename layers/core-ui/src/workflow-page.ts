import type { AddWorkflowInput, StepWho, WorkflowStepView } from "@hyperidle/domain-model";
import { STATE_WORDS, workflowWhen } from "./people-page";
import { programName } from "./sidebar-lists";

/** A step's who, by name: a program by its own name, anyone else by theirs. */
export function whoName(who: StepWho, names: ReadonlyMap<string, string>): string {
	if (who.type === "program") return programName(who.program);
	return names.get(who.type === "agent" ? who.agentId : who.userId) ?? "Someone who left";
}

/** When a step starts, in words; "By hand" when nothing starts it on its own. */
export function startsWords(
	step: Pick<WorkflowStepView, "event" | "filter" | "schedule">,
	steps: readonly Pick<WorkflowStepView, "id">[],
): string {
	const words = workflowWhen(step, steps);
	if (!words) return "By hand";
	if (step.schedule) return `${words} UTC`;
	const object = step.filter?.objectId;
	return `When ${words.charAt(0).toLowerCase()}${words.slice(1)}${object ? ` (only ${object})` : ""}`;
}

/** The steps in one line, for a list: "Claude → Codex → Finn". */
export function stepsLine(
	steps: readonly Pick<WorkflowStepView, "who">[],
	names: ReadonlyMap<string, string>,
): string {
	return steps.map((s) => whoName(s.who, names)).join(" → ");
}

/**
 * The quiet words at the end of a step's row: each earlier step that starts again when this
 * one's task changes — "Back to 1 when stopped". A loop is only a trigger pointing back.
 */
export function loopWords(steps: readonly WorkflowStepView[], i: number): string {
	const here = steps[i];
	if (!here) return "";
	return steps
		.flatMap((s, j) =>
			j < i && s.filter?.step === here.id
				? [
						`Back to ${j + 1} ${s.filter.state ? `when ${STATE_WORDS[s.filter.state]}` : "when it changes"}`,
					]
				: [],
		)
		.join(" · ");
}

/** The examples a team can start from. Each names only programs and the person adding it. */
export function workflowExamples(
	teamId: string,
	you: string,
	newId: () => string,
): { title: string; add: AddWorkflowInput }[] {
	const build = newId();
	const check = newId();
	const write = newId();
	return [
		{
			title: "Ship a change",
			add: {
				teamId,
				name: "Ship a change",
				steps: [
					{
						id: build,
						who: { type: "program", program: "claude" },
						event: "task.changed",
						filter: { step: check, state: "killed" },
						prompt:
							"Build what the task asks and open a pull request. If the review that fired you stopped its task, read why and fix it.",
					},
					{
						id: check,
						who: { type: "program", program: "codex" },
						event: "task.changed",
						filter: { step: build, state: "done" },
						prompt:
							"Review the pull request from the task that fired you. If it is good, mark your task done; if not, say why in your notes and stop your task.",
					},
					{
						who: { type: "person", userId: you },
						event: "task.changed",
						filter: { step: check, state: "done" },
						prompt: "Look at the result and mark this task done when you are happy.",
					},
				],
			},
		},
		{
			title: "Upgrade dependencies every Monday",
			add: {
				teamId,
				name: "Upgrade dependencies",
				steps: [
					{
						who: { type: "program", program: "codex" },
						schedule: "0 9 * * 1",
						prompt: "Upgrade the dependencies and open a pull request.",
					},
				],
			},
		},
		{
			title: "Codex checks Claude",
			add: {
				teamId,
				name: "Second opinion",
				steps: [
					{ id: write, who: { type: "program", program: "claude" }, prompt: "Do the work." },
					{
						who: { type: "program", program: "codex" },
						event: "task.changed",
						filter: { step: write, state: "done" },
						prompt: "Check the work from the task that fired you and say what you found.",
					},
				],
			},
		},
	];
}

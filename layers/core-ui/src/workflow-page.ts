import {
	type AddWorkflowInput,
	DEFAULT_REVIEW_ROUNDS,
	type Step,
	type StepWho,
	type Task,
	type WorkflowView,
} from "@hyperidle/domain-model";
import { workflowWhen } from "./people-page";
import { programName } from "./sidebar-lists";

/** A workflow's who, by name: a program by its own name, anyone else by theirs. */
export function whoName(who: StepWho, names: ReadonlyMap<string, string>): string {
	if (who.type === "program") return programName(who.program);
	return names.get(who.type === "agent" ? who.agentId : who.userId) ?? "Someone who left";
}

/** The work step a review sends back to: the nearest work step above it. */
export function workBefore(steps: readonly Step[], i: number): number {
	let at = i;
	while (at > 0 && steps[at]?.review) at -= 1;
	return at;
}

/** The quiet words at the end of a review row: where it goes back to, and when. Empty for work. */
export function loopWords(steps: readonly Step[], i: number, who: string): string {
	const step = steps[i];
	if (!step?.review) return "";
	const back = `Back to ${workBefore(steps, i) + 1}`;
	if (step.who.type === "person") return `${back} if ${who} asks for changes`;
	const rounds = step.rounds ?? DEFAULT_REVIEW_ROUNDS;
	return `${back} until it passes · up to ${rounds} ${rounds === 1 ? "time" : "times"}`;
}

/** The steps in one line, for a list: "Claude → Codex reviews → Finn reviews". */
export function stepsLine(steps: readonly Step[], names: ReadonlyMap<string, string>): string {
	return steps.map((s) => `${whoName(s.who, names)}${s.review ? " reviews" : ""}`).join(" → ");
}

/** When a workflow starts, in words; "By hand" when nothing starts it on its own. */
export function startsWords(wf: Pick<WorkflowView, "event" | "filter" | "schedule">): string {
	return workflowWhen(wf) || "By hand";
}

export type StepState = "done" | "now" | "later";

/** Where a task stands on each step of its workflow, with the quiet words for the row's end. */
export function stepStates(
	steps: readonly Step[],
	task: Pick<Task, "workflowStep" | "workflowRound" | "state" | "paused">,
): { state: StepState; end: string }[] {
	const at = task.workflowStep ?? 0;
	return steps.map((step, i) => {
		if (task.state === "done" || i < at) return { state: "done", end: "Done" };
		if (i > at) return { state: "later", end: "" };
		if (task.state === "killed" || task.paused === "stopped")
			return { state: "now", end: "Stopped here" };
		if (task.paused === "hold") return { state: "now", end: "On hold" };
		if (task.state === "hold") return { state: "now", end: "Waiting on what it needs first" };
		const round = task.workflowRound + 1;
		const rounds = step.rounds ?? DEFAULT_REVIEW_ROUNDS;
		// At the cap the reviewer is no longer asked: a person decides (docs/objects/user.md#workflows).
		if (step.review && task.state !== "review")
			return { state: "now", end: "Waiting for the work to be sent for review" };
		if (step.review && round > rounds)
			return { state: "now", end: "Sent back too often · a person decides" };
		if (step.review && step.who.type === "person") return { state: "now", end: "Reviewing now" };
		if (step.review) return { state: "now", end: `Reviewing now · round ${round} of ${rounds}` };
		return { state: "now", end: round > 1 ? `Working now · round ${round}` : "Working now" };
	});
}

/** The examples a team can start from. Each names only programs and the person adding it. */
export function workflowExamples(
	teamId: string,
	you: string,
): { title: string; add: AddWorkflowInput }[] {
	return [
		{
			title: "Ship a change",
			add: {
				teamId,
				name: "Ship a change",
				steps: [
					{
						who: { type: "program", program: "claude" },
						does: "Build it and open a pull request.",
					},
					{
						who: { type: "program", program: "codex" },
						review: true,
						does: "Review it against Done when.",
					},
					{ who: { type: "person", userId: you }, review: true, does: "Look at the result." },
				],
			},
		},
		{
			title: "Upgrade dependencies every Monday",
			add: {
				teamId,
				name: "Upgrade dependencies",
				schedule: "0 9 * * 1",
				steps: [
					{
						who: { type: "program", program: "codex" },
						does: "Upgrade the dependencies and open a pull request.",
					},
				],
			},
		},
		{
			title: "Codex reviews Claude",
			add: {
				teamId,
				name: "Second opinion",
				steps: [
					{ who: { type: "program", program: "claude" }, does: "Do the work." },
					{
						who: { type: "program", program: "codex" },
						review: true,
						does: "Review it against Done when.",
					},
				],
			},
		},
	];
}

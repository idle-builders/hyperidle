import type { HyperIdleDb } from "@hyperidle/db";
import type { EditTaskInput, Problem, Step, StepWho } from "@hyperidle/domain-model";
import type { ActionContext } from "./action-types.js";
import type { Task } from "./task-service.js";

/** A workflow's steps, or null when it is gone. Injected from `@hyperidle/user` via the composition root. */
export type WorkflowStepsFn = (
	db: HyperIdleDb,
	workflowId: string,
) => Promise<readonly Step[] | null>;

/** A step's who, as the people and agents in the thread call it. */
export type WhoNameFn = (who: StepWho) => Promise<string>;

export type StepRewrite =
	| {
			readonly ok: true;
			readonly input: EditTaskInput;
			/** The edit moves the task to a step's who: it is handed over even from review or to the same owner. */
			readonly moves: boolean;
	  }
	| { readonly ok: false; readonly problems: readonly Problem[] };

function refuse(code: string, message: string, path: string): StepRewrite {
	return { ok: false, problems: [{ code, message, path }] };
}

/** The edit that gives the task to a work step's who: a named agent, or a fresh run of a program. */
function takenBy(who: StepWho): Pick<EditTaskInput, "ownerAgentId" | "startRun" | "program"> {
	if (who.type === "program") return { startRun: true, program: who.program };
	if (who.type === "agent") return { ownerAgentId: who.agentId };
	return {}; // a person never works a step — StepsSchema refuses it
}

/**
 * The workflow's part of an edit: starting one gives the task to its first step's who; marking a
 * step's task done gives it to the next work step's who, or asks for the review that comes next.
 */
export async function rewriteForWorkflow(
	ctx: ActionContext,
	input: EditTaskInput,
	prev: Task | null,
	stepsOf: WorkflowStepsFn,
	nameOf: WhoNameFn,
): Promise<StepRewrite> {
	if (
		(input.workflowStep !== undefined ||
			input.workflowRound !== undefined ||
			input.reviewMessageId !== undefined) &&
		!ctx.internal
	) {
		return refuse(
			"workflow_internal",
			"Only the workflow moves a task between its steps.",
			"workflowStep",
		);
	}

	// While a task goes through a workflow, its steps decide who has it.
	if (prev?.workflowId && !ctx.internal && (input.ownerAgentId !== undefined || input.startRun)) {
		return refuse(
			"workflow_owner",
			"This task goes through a workflow: its steps decide who has it. After a review, wait for the verdict.",
			"ownerAgentId",
		);
	}

	if (input.workflowId !== undefined) {
		if (prev?.workflowId) {
			return refuse("workflow_already", "This task already goes through a workflow.", "workflowId");
		}
		if (input.ownerAgentId !== undefined || input.startRun) {
			return refuse(
				"workflow_exclusive",
				"The workflow's first step decides who takes the task.",
				"workflowId",
			);
		}
		const steps = await stepsOf(ctx.db, input.workflowId);
		const first = steps?.[0];
		if (!first)
			return refuse("workflow_not_found", `No workflow '${input.workflowId}'.`, "workflowId");
		if (prev?.state === "done" || prev?.state === "killed") {
			return refuse(
				"workflow_task_closed",
				"A finished task cannot start a workflow.",
				"workflowId",
			);
		}
		// The first step's who starts work at once: a waiting task is accepted, a stuck one resumes.
		const start =
			!prev || prev.state === "proposed" || prev.state === "hold"
				? "accepted"
				: prev.state === "blocked" || prev.state === "review"
					? "in_progress"
					: undefined;
		return {
			ok: true,
			moves: true,
			input: {
				...input,
				...takenBy(first.who),
				...(start && input.state === undefined ? { state: start } : {}),
				workflowStep: 0,
				workflowRound: 0,
			},
		};
	}

	if (input.state !== "done" || !prev?.workflowId || prev.state === "done") {
		return { ok: true, input, moves: false };
	}
	const steps = await stepsOf(ctx.db, prev.workflowId);
	if (!steps) return { ok: true, input, moves: false };
	const at = prev.workflowStep ?? 0;
	const here = steps[at];
	// At a review step only the workflow itself moves on, once the review is approved; the worker
	// either waits for the verdict or sends the card this review needs.
	if (here?.review && !(ctx.internal && prev.state === "review")) {
		const reviewer = await nameOf(here.who);
		return prev.state === "review"
			? refuse("workflow_review_open", `This task waits for ${reviewer}'s verdict.`, "state")
			: refuse(
					"workflow_review_next",
					`Send a review with send_message before finishing: ${reviewer} reviews it next.`,
					"state",
				);
	}
	const next = steps[at + 1];
	if (!next) return { ok: true, input, moves: false };
	if (next.review) {
		return refuse(
			"workflow_review_next",
			`Send a review with send_message before finishing: ${await nameOf(next.who)} reviews it next.`,
			"state",
		);
	}
	const { state: _done, ...rest } = input;
	return {
		ok: true,
		moves: true,
		input: {
			...rest,
			...takenBy(next.who),
			...(prev.state === "review" || prev.state === "blocked"
				? { state: "in_progress" as const }
				: {}),
			workflowStep: at + 1,
			workflowRound: 0,
		},
	};
}

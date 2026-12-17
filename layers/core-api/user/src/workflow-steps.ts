/**
 * A workflow task moving between steps. It rides the review cards, verdicts and owner hand-off
 * that already exist. A review card asks the review step's who. A verdict either sends the task
 * back to its work step, or moves it on.
 */
import type { HyperIdleDb } from "@hyperidle/db";
import {
	type ActionResult,
	DEFAULT_REVIEW_ROUNDS,
	type DoneWhenLine,
	type Step,
	StepsSchema,
	type StepWho,
	SYSTEM_ACTOR_ID,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import type { ActionContext } from "./action-types.js";
import { listDefaultRunners } from "./team-lookup.js";
import { findUser, listUsers } from "./user-store.js";
import { getWorkflow } from "./workflows-store.js";

/** The parts of a task its workflow reads. */
export interface StepTask {
	readonly id: string;
	readonly teamId: string;
	readonly state: string;
	readonly doneWhen: readonly DoneWhenLine[];
	readonly startedBy: string | null;
	readonly ownerAgentId: string | null;
	readonly workflowId: string | null;
	readonly workflowStep: number | null;
	readonly workflowRound: number;
}

/** `open_task`, `edit_task` and `send_message`, structurally — `@hyperidle/user` may not import task or thread. */
export interface WorkflowStepsDeps {
	readonly openTask: (ctx: ActionContext, id: string) => Promise<StepTask | undefined>;
	readonly editTask: (
		ctx: ActionContext,
		input: {
			readonly id: string;
			readonly state?: "in_progress" | "done";
			readonly doneWhen?: DoneWhenLine[];
			readonly workflowStep?: number;
			readonly workflowRound?: number;
		},
		workflowRunAuthorizer?: string,
	) => Promise<ActionResult<unknown>>;
	readonly sendMessage: (
		ctx: ActionContext,
		input: { readonly threadId: string; readonly text: string },
	) => Promise<unknown>;
}

/** A workflow's steps, or null when it is gone. */
export async function workflowSteps(db: HyperIdleDb, id: string): Promise<readonly Step[] | null> {
	const row = await getWorkflow(db, id);
	if (!row) return null;
	const parsed = StepsSchema.safeParse(JSON.parse(row.steps));
	return parsed.success ? parsed.data : null;
}

function systemCtx(db: HyperIdleDb, eventBus: EventBus): ActionContext {
	return { actor: SYSTEM_ACTOR_ID, db, eventBus, now: new Date().toISOString(), internal: true };
}

/** The task with its workflow's steps, when it goes through one. */
async function placed(
	ctx: ActionContext,
	taskId: string,
	deps: Pick<WorkflowStepsDeps, "openTask">,
): Promise<{ task: StepTask; steps: readonly Step[]; at: number } | undefined> {
	const task = await deps.openTask(ctx, taskId);
	if (!task?.workflowId || task.workflowStep === null) return undefined;
	const steps = await workflowSteps(ctx.db, task.workflowId);
	return steps ? { task, steps, at: task.workflowStep } : undefined;
}

/** How a message @mentions a step's who: a program as a fresh reviewing run, anyone else by name. */
async function mention(db: HyperIdleDb, who: StepWho): Promise<string | undefined> {
	if (who.type === "program") return `${who.program}/review`;
	return (await findUser(db, { id: who.type === "agent" ? who.agentId : who.userId }))?.name;
}

/**
 * The person who decides once reviews have sent the task back too often: its starter, else the
 * team's default runner, else anyone in the team.
 */
async function decider(db: HyperIdleDb, task: StepTask): Promise<string | undefined> {
	const starter = task.startedBy ? await findUser(db, { id: task.startedBy }) : undefined;
	if (starter?.kind === "human") return starter.name;
	const runnerId = (await listDefaultRunners(db, [task.teamId])).get(task.teamId);
	const runner = runnerId ? await findUser(db, { id: runnerId }) : undefined;
	if (runner) return runner.name;
	const [anyone] = await listUsers(db, { kind: "human", teamIds: [task.teamId], status: "active" });
	return anyone?.name;
}

/** A review card on a workflow task: it is now at the review step, and that step's who is asked. */
export async function askReviewer(
	db: HyperIdleDb,
	eventBus: EventBus,
	taskId: string,
	review: { readonly id: string; readonly threadId: string },
	deps: WorkflowStepsDeps,
): Promise<void> {
	const ctx = systemCtx(db, eventBus);
	const found = await placed(ctx, taskId, deps);
	if (found?.task.state !== "review") return;
	const { task, steps } = found;
	let at = found.at;
	if (!steps[at]?.review) {
		if (!steps[at + 1]?.review) return;
		at += 1;
		await deps.editTask(ctx, { id: task.id, workflowStep: at });
	}
	const step = steps[at] as Step;
	const rounds = step.rounds ?? DEFAULT_REVIEW_ROUNDS;
	const reviewer = await mention(db, step.who);
	if (task.workflowRound >= rounds) {
		// With no person to name, the note still stands in the thread for whoever reads it.
		const person = await decider(db, task);
		await deps.sendMessage(ctx, {
			threadId: review.threadId,
			text: `${person ? `@${person} ` : ""}This was sent back ${task.workflowRound} times. A person needs to decide review ${review.id}: approve it, or send it back with a note.`,
		});
		return;
	}
	if (!reviewer) return;
	await deps.sendMessage(ctx, {
		threadId: review.threadId,
		text: `@${reviewer} Step ${at + 1} of ${steps.length}: ${step.does ?? "review the work above against its Done when"}. Give your verdict on review ${review.id}: approve it, or send it back with a note.`,
	});
}

/**
 * A verdict on a workflow task's review settles it; false when the task is not at a workflow's
 * review. Sent back: it returns to its work step, one round more. Approved: on to the next review
 * (its worker sends a new card), or to the next work step's who, or done.
 */
export async function afterVerdict(
	verdictCtx: ActionContext,
	taskId: string,
	decision: "approve" | "reject",
	reviewSenderId: string,
	deps: WorkflowStepsDeps,
): Promise<boolean> {
	const ctx = systemCtx(verdictCtx.db, verdictCtx.eventBus);
	const found = await placed(ctx, taskId, deps);
	if (!found?.steps[found.at]?.review || found.task.state !== "review") return false;
	const { task, steps, at } = found;
	if (decision === "reject") {
		let work = at;
		while (work > 0 && steps[work]?.review) work -= 1;
		await deps.editTask(ctx, {
			id: task.id,
			state: "in_progress",
			workflowStep: work,
			workflowRound: task.workflowRound + 1,
		});
	} else if (steps[at + 1]?.review) {
		// The send-backs count from the start of the work step, across all its reviews.
		await deps.editTask(ctx, { id: task.id, state: "in_progress", workflowStep: at + 1 });
	} else {
		// The next step works, or none is left: finishing this step moves the task on.
		const doneWhen = task.doneWhen.map((line) =>
			line.by === "review" && line.state === "open" ? { ...line, state: "met" as const } : line,
		);
		const input = { id: task.id, state: "done" as const, doneWhen };
		if (steps[at + 1]?.who.type === "program") {
			const moved = await deps.editTask(ctx, input, verdictCtx.actor);
			// A worker can request review elsewhere while authorizing the new run to join its task thread.
			if (
				!moved.ok &&
				moved.problems.some((problem) => problem.code === "not_found") &&
				reviewSenderId === task.ownerAgentId &&
				reviewSenderId !== verdictCtx.actor
			) {
				await deps.editTask(ctx, input, reviewSenderId);
			}
		} else {
			await deps.editTask(ctx, input);
		}
	}
	return true;
}

/** An agent may give the verdict while a workflow task waits on a review step an agent or program does. */
export async function agentMayDecide(
	db: HyperIdleDb,
	eventBus: EventBus,
	taskId: string,
	deps: Pick<WorkflowStepsDeps, "openTask">,
): Promise<boolean> {
	const found = await placed(systemCtx(db, eventBus), taskId, deps);
	const step = found?.steps[found.at];
	if (!(found && step?.review) || step.who.type === "person") return false;
	return (
		found.task.state === "review" &&
		found.task.workflowRound < (step.rounds ?? DEFAULT_REVIEW_ROUNDS)
	);
}

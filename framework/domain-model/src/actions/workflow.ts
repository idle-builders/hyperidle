import { z } from "zod";
import { TASK_STATES } from "../types.js";
import type { ActionDeclaration } from "./action.js";
import { OBJECT_EVENTS } from "./user.js";

/** Who a step's task is for: a program (a fresh run), a named agent, or a person. */
export const StepWhoSchema = z.discriminatedUnion("type", [
	z.object({ type: z.literal("program"), program: z.string().min(1) }).strict(),
	z.object({ type: z.literal("agent"), agentId: z.string().min(1) }).strict(),
	z.object({ type: z.literal("person"), userId: z.string().min(1) }).strict(),
]);
export type StepWho = z.infer<typeof StepWhoSchema>;

/**
 * Narrows an event trigger. `objectId` limits it to one object; `state` to a task landing in that
 * state; `step` to a task one step of the same workflow made — "step X became done, killed, …",
 * the one event a workflow adds, for chaining and looping back.
 */
export const WorkflowFilterSchema = z
	.object({
		objectId: z.string().min(1).optional(),
		state: z.enum(TASK_STATES).optional(),
		step: z.string().min(1).optional(),
	})
	.strict();
export type WorkflowFilter = z.infer<typeof WorkflowFilterSchema>;

/** A step as read: a routine — its trigger, its who, and its prompt. */
export const WorkflowStepViewSchema = z.object({
	id: z.string(),
	who: StepWhoSchema,
	/** No event and no schedule: it starts only by hand. */
	event: z.enum(OBJECT_EVENTS).nullable(),
	filter: WorkflowFilterSchema.nullable(),
	schedule: z.string().nullable(),
	nextRunAt: z.string().nullable(),
	/** What the who is told, from the step's prompt document. Empty before one is written. */
	prompt: z.string(),
	/** The prompt document; null before one is written. */
	documentId: z.string().nullable(),
});
export type WorkflowStepView = z.infer<typeof WorkflowStepViewSchema>;

export const WorkflowViewSchema = z.object({
	id: z.string(),
	teamId: z.string(),
	name: z.string(),
	paused: z.boolean(),
	steps: z.array(WorkflowStepViewSchema),
});
export type WorkflowView = z.infer<typeof WorkflowViewSchema>;

export const SearchWorkflowsInputSchema = z
	.object({
		ids: z.array(z.string()).optional(),
		teamIds: z.array(z.string()).optional(),
		/** All workflows with a step this agent does. */
		agentId: z.string().optional(),
	})
	.strict();
export type SearchWorkflowsInput = z.infer<typeof SearchWorkflowsInputSchema>;

export const searchWorkflows: ActionDeclaration<SearchWorkflowsInput, WorkflowView[]> = {
	name: "search_workflows",
	sentence: "List workflows. No filter returns all; filter by ids, teams or an agent one does.",
	input: SearchWorkflowsInputSchema,
	output: z.array(WorkflowViewSchema),
};

/**
 * A step as written. A known `id` keeps that step; a new `id` names a new step, so another step's
 * `filter.step` can point at it in the same call; no `id` makes one up.
 */
export const StepInputSchema = z
	.object({
		id: z.string().min(1).optional(),
		who: StepWhoSchema,
		event: z.enum(OBJECT_EVENTS).optional(),
		filter: WorkflowFilterSchema.optional(),
		schedule: z.string().min(1).optional(),
		/** What the who is told. Left out, a kept step keeps its prompt. */
		prompt: z.string().optional(),
	})
	.strict();
export type StepInput = z.infer<typeof StepInputSchema>;

const AddWorkflowSchema = z
	.object({
		teamId: z.string().min(1),
		name: z.string().min(1),
		paused: z.boolean().optional(),
		steps: z.array(StepInputSchema).min(1).max(20),
	})
	.strict();
export type AddWorkflowInput = z.infer<typeof AddWorkflowSchema>;

const ChangeWorkflowSchema = z
	.object({
		id: z.string().min(1),
		name: z.string().min(1).optional(),
		paused: z.boolean().optional(),
		/** The whole list, in order: steps left out are removed. */
		steps: z.array(StepInputSchema).min(1).max(20).optional(),
	})
	.strict();
export type ChangeWorkflowInput = z.infer<typeof ChangeWorkflowSchema>;

const EditWorkflowInputSchema = z
	.object({
		add: z.array(AddWorkflowSchema).optional(),
		change: z.array(ChangeWorkflowSchema).optional(),
		remove: z.array(z.string().min(1)).optional(),
		/** Step ids to fire now, by hand. */
		run: z.array(z.string().min(1)).optional(),
	})
	.strict();
export type EditWorkflowInput = z.infer<typeof EditWorkflowInputSchema>;

export const editWorkflow: ActionDeclaration<EditWorkflowInput, WorkflowView[]> = {
	name: "edit_workflow",
	sentence:
		"Create, change, remove or run workflows. A workflow is a team's chain of steps; each step is a routine — a who, a prompt and a trigger (an event, a schedule, or none for by hand). Filter `step` chains steps: it fires when a task that step made changes (with `state`, when it lands there).",
	input: EditWorkflowInputSchema,
	output: z.array(WorkflowViewSchema),
};

export const WORKFLOW_ACTIONS = {
	search_workflows: searchWorkflows,
	edit_workflow: editWorkflow,
} as const;

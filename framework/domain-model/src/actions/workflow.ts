import { z } from "zod";
import { TASK_STATES } from "../types.js";
import type { ActionDeclaration } from "./action.js";
import { OBJECT_EVENTS } from "./user.js";

/** Who does a step: a program (a fresh run), a named agent, or — on a review step only — a person. */
export const StepWhoSchema = z.discriminatedUnion("type", [
	z.object({ type: z.literal("program"), program: z.string().min(1) }).strict(),
	z.object({ type: z.literal("agent"), agentId: z.string().min(1) }).strict(),
	z.object({ type: z.literal("person"), userId: z.string().min(1) }).strict(),
]);
export type StepWho = z.infer<typeof StepWhoSchema>;

/** A review step sends back to the work before it at most this many times, then asks a person. */
export const DEFAULT_REVIEW_ROUNDS = 5;

/**
 * One step. A work step's who works the task; a review step's who approves it (on to the next
 * step) or sends it back to the work before it.
 */
export const StepSchema = z
	.object({
		who: StepWhoSchema,
		review: z.boolean().optional(),
		/** What the step's who is asked to do, in a line. */
		does: z.string().min(1).max(500).optional(),
		/** Review steps only: send-backs before a person decides. */
		rounds: z.number().int().min(1).max(10).optional(),
	})
	.strict();
export type Step = z.infer<typeof StepSchema>;

/** The first step works; a person may only review; only a review step has rounds. */
export const StepsSchema = z
	.array(StepSchema)
	.min(1)
	.max(10)
	.superRefine((steps, issue) => {
		if (steps[0]?.review) issue.addIssue({ code: "custom", message: "The first step works." });
		steps.forEach((step, i) => {
			if (step.who.type === "person" && !step.review)
				issue.addIssue({ code: "custom", message: "A person can only review.", path: [i] });
			if (step.rounds !== undefined && !step.review)
				issue.addIssue({ code: "custom", message: "Only a review step has rounds.", path: [i] });
		});
	});

/**
 * Narrows a workflow to exactly the matching event state transition — only valid with
 * task.created or task.changed, and state must be one of the task lifecycle values.
 */
export const WorkflowFilterSchema = z
	.object({
		objectId: z.string().min(1).optional(),
		state: z.enum(TASK_STATES).optional(),
	})
	.strict();
export type WorkflowFilter = z.infer<typeof WorkflowFilterSchema>;

export const WorkflowViewSchema = z.object({
	id: z.string(),
	teamId: z.string(),
	name: z.string(),
	event: z.enum(OBJECT_EVENTS).nullable(),
	filter: WorkflowFilterSchema.nullable(),
	schedule: z.string().nullable(),
	paused: z.boolean(),
	nextRunAt: z.string().nullable(),
	steps: z.array(StepSchema),
	/** The prompt document id — the step's instruction. Null before one is written. */
	documentId: z.string().nullable(),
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
	sentence: "List workflows. No filter returns all; filter by ids, teams or the agent they run.",
	input: SearchWorkflowsInputSchema,
	output: z.array(WorkflowViewSchema),
};

const AddWorkflowSchema = z
	.object({
		teamId: z.string().min(1),
		name: z.string().min(1),
		event: z.enum(OBJECT_EVENTS).optional(),
		filter: WorkflowFilterSchema.optional(),
		schedule: z.string().min(1).optional(),
		/** The step's instruction text. Empty string makes an empty document. */
		prompt: z.string().nullable().optional(),
		paused: z.boolean().optional(),
		steps: StepsSchema,
	})
	.strict();
export type AddWorkflowInput = z.infer<typeof AddWorkflowSchema>;

const ChangeWorkflowSchema = z
	.object({
		id: z.string().min(1),
		name: z.string().min(1).optional(),
		/** Null on both event and schedule makes it start only by hand. */
		event: z.enum(OBJECT_EVENTS).nullable().optional(),
		filter: WorkflowFilterSchema.nullable().optional(),
		schedule: z.string().min(1).nullable().optional(),
		prompt: z.string().nullable().optional(),
		paused: z.boolean().optional(),
		steps: StepsSchema.optional(),
	})
	.strict();

const EditWorkflowInputSchema = z
	.object({
		add: z.array(AddWorkflowSchema).optional(),
		change: z.array(ChangeWorkflowSchema).optional(),
		remove: z.array(z.string().min(1)).optional(),
	})
	.strict();
export type EditWorkflowInput = z.infer<typeof EditWorkflowInputSchema>;

export const editWorkflow: ActionDeclaration<EditWorkflowInput, WorkflowView[]> = {
	name: "edit_workflow",
	sentence:
		"Create, update or remove workflows. Add needs teamId, name and steps; an event or a schedule starts it on its own, and edit_task's workflowId starts it on a task by hand.",
	input: EditWorkflowInputSchema,
	output: z.array(WorkflowViewSchema),
};

export const WORKFLOW_ACTIONS = {
	search_workflows: searchWorkflows,
	edit_workflow: editWorkflow,
} as const;

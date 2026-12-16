import { z } from "zod";
import { TASK_STATES } from "../types.js";
import type { ActionDeclaration } from "./action.js";
import { OBJECT_EVENTS } from "./user.js";

/** What it makes do — program (stateless run) or a named agent. */
export const StepWhoSchema = z.discriminatedUnion("type", [
	z.object({ type: z.literal("program"), program: z.string().min(1) }).strict(),
	z.object({ type: z.literal("agent"), agentId: z.string().min(1) }).strict(),
]);
export type StepWho = z.infer<typeof StepWhoSchema>;

export const StepSchema = z
	.object({
		who: StepWhoSchema,
	})
	.strict();
export type Step = z.infer<typeof StepSchema>;

/**
 * Narrows a workflow to exactly the matching event state transition — only valid with
 * task.created or task.changed, and state must be one of the task lifecycle values.
 */
export const WorkflowFilterSchema = z
	.object({
		objectId: z.string().min(1).optional(),
		state: z.enum(TASK_STATES).optional(),
	})
	.strict()
	.refine(
		(f) => f.state === undefined || f.objectId === undefined,
		"A state filter applies to any task, not one specific object.",
	);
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
	/** Exactly one step in phase A. */
	steps: z.array(StepSchema),
	/** The prompt document id — the step's instruction. Null before one is written. */
	documentId: z.string().nullable(),
});
export type WorkflowView = z.infer<typeof WorkflowViewSchema>;

export const SearchWorkflowsInputSchema = z
	.object({
		ids: z.array(z.string()).optional(),
		teamIds: z.array(z.string()).optional(),
		/** All workflows whose only step names this agent. */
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
		steps: z.array(StepSchema).length(1),
	})
	.strict();
export type AddWorkflowInput = z.infer<typeof AddWorkflowSchema>;

const ChangeWorkflowSchema = z
	.object({
		id: z.string().min(1),
		name: z.string().min(1).optional(),
		event: z.enum(OBJECT_EVENTS).optional(),
		filter: WorkflowFilterSchema.optional(),
		schedule: z.string().min(1).optional(),
		prompt: z.string().nullable().optional(),
		paused: z.boolean().optional(),
		steps: z.array(StepSchema).length(1).optional(),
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
		"Create, update or remove workflows. Add needs teamId, name, trigger and exactly one step.",
	input: EditWorkflowInputSchema,
	output: z.array(WorkflowViewSchema),
};

export const WORKFLOW_ACTIONS = {
	search_workflows: searchWorkflows,
	edit_workflow: editWorkflow,
} as const;

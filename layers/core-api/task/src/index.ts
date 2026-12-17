/**
 * Barrel for @hyperidle/task (core-api Layer, SQL-owning Service).
 * Typed functions only — must NOT re-export the raw `tasks` pgTable object (table ownership).
 * `edit_task` is the only write; nothing outside it appends a task `changes` row.
 */
export type { Action, ActionContext } from "./action-types.js";
export { checkAndUnblockDependents, handleDependencyKilled } from "./dependency-watcher.js";
export {
	CapacityExceededError,
	InvalidTransitionError,
	TaskCycleError,
	TaskDependencyBlockedError,
	TaskDependencyKilledError,
	TaskDependencyNotFoundError,
	TaskInvalidTransitionError,
} from "./errors.js";
export { createTaskActions, type TaskActionsDeps, type TaskInboxTell } from "./task-actions.js";
export { registerTaskLiveUpdates } from "./task-live-updates.js";
// -- task-service (tasks repository — the sole table path) --
export type {
	AppendNoteOp,
	Task,
	TaskPatch,
	TaskUpdatePatch,
	TransitionGuard,
	TransitionSpec,
	WorkEntity,
	WorkFilter,
} from "./task-service.js";
export {
	addTaskTokens,
	countTeamTasksInProgress,
	create,
	get,
	hasUnfinishedWorkflowTasks,
	list,
	listAncestorIds,
	listSubtreeIds,
	MAX_TASK_DEPTH,
	maxSiblingPosition,
	taskDispatchAttemptStore,
	transition,
	transitionTaskToInProgress,
	update,
} from "./task-service.js";

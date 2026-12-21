import { createLogger } from "@hyperidle/diagnostics";
import {
	type ActionResult,
	type EditTaskInput,
	parseTaskDependencies,
	type TaskView,
} from "@hyperidle/domain-model";
import type { ActionContext } from "./action-types.js";
import { hasUnfinishedDependency, list, type Task } from "./task-service.js";

const logger = createLogger({ pkg: "task.dependency-watcher" });

/** The shape `edit_task`'s own bound `run` function has — injected so this module never imports `task-actions.ts` (that file is what calls INTO this one). */
type EditTask = (ctx: ActionContext, input: EditTaskInput) => Promise<ActionResult<TaskView>>;

/**
 * After a task completes, check all tasks that depend on it.
 * If all dependencies are now done and the dependent is in `hold`, auto-transition to `accepted`.
 *
 * @lore: SQL pre-filters on hold-state rows by JSON-quoted completedTaskId — quoting prevents prefix collisions ("dep-1" must not match "dep-12")
 */
export async function checkAndUnblockDependents(
	ctx: ActionContext,
	completedTaskId: string,
	editTask: EditTask,
): Promise<void> {
	const candidates = await list(ctx.db, "task", { dependencyId: completedTaskId, state: "hold" });

	for (const task of candidates) {
		const deplist = dependenciesOf(task);
		if (!deplist.includes(completedTaskId)) continue;

		if (await hasUnfinishedDependency(ctx.db, deplist)) continue;

		const result = await editTask(ctx, { id: task.id, state: "accepted" });
		if (!result.ok) {
			logger.warn("dependency-watcher: auto-accept refused", {
				taskId: task.id,
				problems: result.problems,
			});
		}
	}
}

/**
 * After a task is killed, drop the killed id from every dependent.
 * `hold` dependents reset to `proposed` — their premise is gone, so they are not freed to start.
 */
export async function handleDependencyKilled(
	ctx: ActionContext,
	killedTaskId: string,
	editTask: EditTask,
): Promise<void> {
	const candidates = await list(ctx.db, "task", { dependencyId: killedTaskId });

	for (const task of candidates) {
		const deplist = dependenciesOf(task);
		if (!deplist.includes(killedTaskId)) continue;

		const remaining = deplist.filter((id) => id !== killedTaskId);
		const result = await editTask(ctx, {
			id: task.id,
			dependencies: remaining.length > 0 ? remaining : null,
			...(task.state === "hold" ? { state: "proposed" as const } : {}),
		});
		if (!result.ok) {
			logger.warn("dependency-watcher: dependency-killed cleanup refused", {
				taskId: task.id,
				problems: result.problems,
			});
		}
	}
}

function dependenciesOf(task: Task): readonly string[] {
	const parsed = parseTaskDependencies(task.dependencies);
	if (parsed.ok) return parsed.ids;
	if (parsed.reason === "not_array") {
		logger.warn("dependency-watcher: dependencies is not a JSON array", {
			taskId: task.id,
			value: task.dependencies,
		});
	} else {
		logger.warn("dependency-watcher: failed to parse dependencies JSON", {
			taskId: task.id,
			error: parsed.error instanceof Error ? parsed.error.message : String(parsed.error),
		});
	}
	return [];
}

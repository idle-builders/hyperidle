import type { HyperIdleDb } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { EventBus, ObjectChangeEvent } from "@hyperidle/event-bus";
import { PendingWork } from "@hyperidle/event-bus";
import { get, list, listAncestorIds } from "./task-service.js";

const logger = createLogger({ pkg: "task.live-updates" });

type Push = (topic: string, envelope: unknown) => void;

function nudge(push: Push, topic: string, event: ObjectChangeEvent): void {
	push(topic, {
		type: "update",
		topic,
		kind: event.type,
		data: {
			id: event.change.id,
			object: event.change.object,
			objectId: event.change.objectId,
			actor: event.change.actor,
			at: event.change.at,
		},
	});
}

/** The task and every task above it: a change below moves the parents' status counts too. */
async function nudgeChain(
	db: HyperIdleDb,
	push: Push,
	taskId: string,
	event: ObjectChangeEvent,
): Promise<void> {
	for (const id of [taskId, ...(await listAncestorIds(db, taskId))])
		nudge(push, `task:${id}`, event);
}

/**
 * Live updates for Work: a task change nudges `tasks` and the task with everything above it; a
 * message in a task's own thread nudges the same chain, because a question or review there
 * changes the task's need and its parents' open counts. Clients refetch on a nudge.
 */
export function registerTaskLiveUpdates(
	db: HyperIdleDb,
	eventBus: EventBus,
	push: Push,
): () => Promise<void> {
	const pending = new PendingWork();
	const failed = (event: ObjectChangeEvent) => (error: unknown) =>
		logger.error("task nudge failed", { changeId: event.change.id, error: String(error) });
	const onTask = (event: ObjectChangeEvent): void => {
		nudge(push, "tasks", event);
		pending.track(nudgeChain(db, push, event.change.objectId, event).catch(failed(event)));
		// @lore: hold-lift must nudge the owner agent's runner — no new inbox row is created on resume, so without this the agent waits up to 30 s for the sweep.
		if (event.type === "task.changed" && event.change.after.paused === null) {
			pending.track(
				get(db, "task", event.change.objectId)
					.then((task) => {
						if (task?.ownerAgentId) nudge(push, `user:${task.ownerAgentId}`, event);
					})
					.catch(failed(event)),
			);
		}
	};
	const onThread = (event: ObjectChangeEvent): void => {
		pending.track(
			list(db, "task", { threadId: event.change.objectId })
				.then(async (hosts) => {
					for (const host of hosts) await nudgeChain(db, push, host.id, event);
				})
				.catch(failed(event)),
		);
	};
	const unsubscribers = [
		eventBus.on("task.created", onTask),
		eventBus.on("task.changed", onTask),
		eventBus.on("thread.message", onThread),
		eventBus.on("thread.changed", onThread),
	];
	return () => {
		for (const unsubscribe of unsubscribers) unsubscribe();
		return pending.drain();
	};
}

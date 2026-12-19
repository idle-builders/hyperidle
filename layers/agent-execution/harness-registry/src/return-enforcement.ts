import {
	type HarnessEvent,
	isAsk,
	isRequiredReturnAction,
	mentionsSomeone,
} from "@hyperidle/harness-protocol";
import type { EnforcementEntry, EnforcementRegistry } from "./enforcement-registry.js";

interface ReturnGate {
	observe(event: HarnessEvent): void;
	readonly returned: boolean;
	/** The run asked (a review or a question) and waits on the answer in the same session. */
	readonly waiting: boolean;
	/** The answer reached the session: the wait is over and the next turn must return again. */
	resumed(): (() => void) | undefined;
}

interface ReturnEnforcement extends EnforcementRegistry {
	/**
	 * `requiredReturnActions` narrows the predicate: only a tool call naming one of these flips `returned`. Absent = any member of the closed return set.
	 * `taskId` — session's own task id; closed over for `edit_task`'s own-task gate. Absent for a task-free session.
	 */
	createGate(
		requiredReturnActions?: readonly string[],
		taskId?: string,
		ownerAgentId?: string,
	): ReturnGate;
	observe(gate: ReturnGate, event: HarnessEvent): void;
	evaluate(
		gate: ReturnGate,
		endReason: "completed" | "crashed" | "stopped",
	): "returned" | "not_returned";
}

export function createReturnEnforcement(): ReturnEnforcement {
	const entries = new Map<string, EnforcementEntry>();
	return {
		register(sessionId, entry) {
			entries.set(sessionId, entry);
		},
		get(sessionId) {
			return entries.get(sessionId);
		},
		incrementForce(sessionId) {
			const entry = entries.get(sessionId);
			if (entry) entry.forceCount += 1;
		},
		unregister(sessionId) {
			entries.delete(sessionId);
		},
		createGate(requiredReturnActions, taskId, ownerAgentId) {
			let returned = false;
			let waiting = false;
			return {
				observe(event) {
					if (event.type !== "tool_call") return;
					if (isAsk(event.toolName, event.args)) {
						waiting = true;
					} else if (
						isRequiredReturnAction(
							event.toolName,
							requiredReturnActions,
							event.args,
							taskId,
							ownerAgentId,
						)
					) {
						returned = true;
						waiting = false;
					} else if (!returned && mentionsSomeone(event.toolName, event.args)) {
						waiting = true;
					}
				},
				get returned() {
					return returned;
				},
				get waiting() {
					return waiting;
				},
				resumed() {
					waiting = false;
					return () => {
						if (!returned) waiting = true;
					};
				},
			};
		},
		observe(gate, event) {
			gate.observe(event);
		},
		evaluate(gate, endReason) {
			// A waiting run asked and ended its turn on purpose; the answer brings it back.
			return endReason !== "completed" || gate.returned || gate.waiting
				? "returned"
				: "not_returned";
		},
	};
}

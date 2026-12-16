import type { HyperIdleDb } from "@hyperidle/db";
import type { EventBus } from "@hyperidle/event-bus";
import type { PolicyDeps } from "@hyperidle/policy";
import { buildCoreActions } from "../actions/compose.js";
import { registerCoreDomainServices } from "../service-bootstrap.js";

/** Start the server's domain services (lifecycle propagation and friends) as production does. */
export function startDomainServices(
	db: HyperIdleDb,
	eventBus: EventBus,
): { readonly sendMessage: PolicyDeps["sendMessage"]; stop(): void } {
	const actions = buildCoreActions({});
	const run = (name: string) => {
		const action = actions.find((a) => a.declaration.name === name);
		if (!action) throw new Error(`${name} action not found`);
		return action.run;
	};
	const sendMessage = run("send_message") as PolicyDeps["sendMessage"];
	const disposers = registerCoreDomainServices({
		db,
		eventBus,
		editTask: run("edit_task") as PolicyDeps["editTask"],
		sendMessage,
	});
	return {
		sendMessage,
		stop: () => {
			for (const dispose of disposers) dispose();
		},
	};
}

export interface TaskDispatch {
	readonly occasion: "accepted" | "retry" | "owner_handoff";
	readonly ownerAgentId: string;
}

/** Pickup uses the resolved owner. Only an explicit reassignment of active work is a handoff. */
export function decideTaskDispatch({
	prevState,
	prevOwnerAgentId,
	resolvedState,
	nextOwnerAgentId,
	explicitOwnerAgentId,
}: {
	prevState: string | undefined;
	prevOwnerAgentId: string | null | undefined;
	resolvedState: string;
	nextOwnerAgentId: string | null;
	explicitOwnerAgentId: string | null | undefined;
}): TaskDispatch | null {
	const active = prevState === "accepted" || prevState === "in_progress";
	if (!active && resolvedState === "accepted" && nextOwnerAgentId) {
		return {
			occasion: prevState === "hold" ? "retry" : "accepted",
			ownerAgentId: nextOwnerAgentId,
		};
	}
	if (active && explicitOwnerAgentId && explicitOwnerAgentId !== prevOwnerAgentId) {
		return { occasion: "owner_handoff", ownerAgentId: explicitOwnerAgentId };
	}
	return null;
}

export class ConcurrencyLimitError extends Error {
	constructor(
		public readonly agentId: string,
		public readonly workingFolder: string,
	) {
		super(`Agent '${agentId}' already has a live session in ${workingFolder}`);
		this.name = "ConcurrencyLimitError";
	}
}

export class TargetAgentNotRunnableError extends Error {
	constructor(public readonly agentId: string) {
		super(`Agent '${agentId}' is not a runnable AI agent (deactivated after admission was baked)`);
		this.name = "TargetAgentNotRunnableError";
	}
}

/**
 * Thrown by session provisioning when no registered adapter matches the agent's harnessType.
 */
export class NoEligibleHarnessError extends Error {
	constructor(
		public readonly harnessType: string,
		reason?: string,
	) {
		super(
			`No registered adapter matches harness type '${harnessType}'${reason ? ` — ${reason}` : ""}. ` +
				`Sign in to an agent program on this computer (Agent programs on your page), or pick another under Runs on in the agent's Edit dialog.`,
		);
		this.name = "NoEligibleHarnessError";
	}
}

/** A run can retry once an eligible adapter has room. */
export class PoolAtCapacityError extends Error {
	constructor(reason: string) {
		super(reason);
		this.name = "PoolAtCapacityError";
	}
}

/**
 * The pool supplies the reason so automatic selection can distinguish missing,
 * disabled, and incompatible adapters in the durable failure record.
 */
export class NoAvailableHarnessError extends Error {
	constructor(public readonly reason: string) {
		super(`Could not select a harness to run this agent — ${reason}`);
		this.name = "NoAvailableHarnessError";
	}
}

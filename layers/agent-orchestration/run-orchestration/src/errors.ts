/**
 * Thrown when one or more git repos attached to an agent's space could not be
 * mounted as a worktree. The session does not start — working in an empty
 * folder would silently discard the agent's work.
 */
export class GitMountError extends Error {
	constructor(public readonly failures: ReadonlyArray<{ name: string; error: string }>) {
		const list = failures.map((f) => `'${f.name}'`).join(", ");
		super(
			`Could not attach ${failures.length === 1 ? "repo" : "repos"} ${list} to this run. ` +
				`Check that the branch is not already open in another run, the repo is accessible, and there is enough disk space. ` +
				`Details: ${failures.map((f) => `${f.name}: ${f.error}`).join("; ")}`,
		);
		this.name = "GitMountError";
	}
}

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

function gitMountReason(error: string): string {
	const branch = error.match(/'([^']+)' is already (?:checked out|used by worktree)/i)?.[1];
	if (branch) return `The branch '${branch}' is already checked out elsewhere.`;
	if (/no space left on device|ENOSPC/i.test(error)) return "The disk is full.";
	if (/could not lock config file|\.lock['"]?: File exists/i.test(error)) {
		return "Git could not lock the repo. Another Git operation may be in progress.";
	}
	if (/already exists and is not an empty directory|fatal: '[^']+' already exists$/im.test(error)) {
		return "A folder or file already occupies the repo's destination.";
	}
	const detail = error
		.trim()
		.split("\n")
		.at(-1)
		?.replace(/^(?:error|fatal):\s*/i, "");
	return detail ? `Git reported: ${detail}` : "Git did not give a reason.";
}

/**
 * Thrown when one or more git repos attached to an agent's space could not be
 * mounted as a worktree. The session does not start — working in an empty
 * folder would silently discard the agent's work.
 */
export class GitMountError extends Error {
	constructor(public readonly failures: ReadonlyArray<{ name: string; error: string }>) {
		super(
			failures
				.map(
					({ name, error }) =>
						`Could not attach repo '${name}' to this run. ${gitMountReason(error)}`,
				)
				.join(" "),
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

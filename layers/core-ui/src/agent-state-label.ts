/**
 * Returns the short status label shown in an agent's tbox — the same decision
 * the UserPage tbox renders so it can be tested as a pure function.
 */
export function agentStateLabel(params: {
	readonly agent: boolean;
	readonly paused: boolean;
	readonly hasSessions: boolean;
	readonly isMe: boolean;
}): string {
	const { agent, paused, hasSessions, isMe } = params;
	if (!agent) return isMe ? "You" : "Person";
	if (paused) return "Paused";
	if (hasSessions) return "Working";
	return "Idle";
}

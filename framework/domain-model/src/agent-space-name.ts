/** Directory component for an agent or its owner's shared run space. */
export function agentSpaceSlug(name: string, run = false): string {
	// @lore: All run programs share the owner's existing Claude folder. Its path holds linked repos and is used by Claude resume.
	const spaceName = run ? name.replace(/^[^ ]+ for /, "Claude for ") : name;
	return (
		spaceName
			.trim()
			.replace(/[/\\<>:"|?*]/g, "")
			.replace(/\p{Cc}/gu, "")
			.replace(/\s+/g, "-")
			.replace(/^-+|-+$/g, "")
			.slice(0, 64) || "agent"
	);
}

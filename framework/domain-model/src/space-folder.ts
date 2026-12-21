export const SANDBOX_SCAFFOLDING_PATHS = [
	".fabric",
	"context",
	"knowledge",
	"work",
	"AGENTS.md",
	"CLAUDE.md",
	".mcp.json",
	".claude",
	".agents",
	".codex",
] as const;

/**
 * Top-level names that are always reserved in an agent's space directory.
 * None of these names may be used for a folder link.
 */
export const RESERVED_SPACE_NAMES = new Set([
	"conversations",
	"tasks",
	".codex-owner",
	".git",
	...SANDBOX_SCAFFOLDING_PATHS.map((name) => name.toLowerCase()),
]);

/** Reject a folder name that would be unsafe or reserved. */
export function validateSpaceFolderName(name: string): "INVALID_NAME" | "RESERVED_NAME" | null {
	if (!name || name === "." || name === "..") return "INVALID_NAME";
	if (name.includes("/") || name.includes("\\")) return "INVALID_NAME";
	if (RESERVED_SPACE_NAMES.has(name.toLowerCase())) return "RESERVED_NAME";
	return null;
}

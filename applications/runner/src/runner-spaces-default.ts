import * as path from "node:path";

/**
 * Returns the default HYPERIDLE_SPACES_DIR for a runner launched in dev or
 * test mode; returns undefined in production so agent-space.ts falls back to
 * ~/.hyperidle/spaces.
 */
// @lore: mode==="dev" catches the runner's own `npm run dev` (sets npm_lifecycle_event, not NODE_ENV).
export function runnerSpacesDirDefault(
	mode: string | undefined,
	dataDir: string,
): string | undefined {
	if (mode === "development" || mode === "test" || mode === "dev") {
		return path.join(dataDir, "spaces");
	}
	return undefined;
}

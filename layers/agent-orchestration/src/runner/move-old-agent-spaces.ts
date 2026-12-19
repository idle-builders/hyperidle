import * as os from "node:os";
import * as path from "node:path";
import { moveAgentSpaces, spacesRoot } from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";

/**
 * Move agent spaces still in the old visible `~/HyperIdle` into the current root.
 * Runs at runner start, before any session can hold a space open.
 */
export function moveOldAgentSpaces(db: RunnerDb): Promise<void> {
	const home = os.homedir();
	return moveAgentSpaces(db, {
		from: path.join(home, "HyperIdle"),
		to: spacesRoot(),
		// Owner-login Claude runs inherit this process's config dir, so their history lives there.
		claudeHome: process.env.CLAUDE_CONFIG_DIR ?? path.join(home, ".claude"),
	});
}

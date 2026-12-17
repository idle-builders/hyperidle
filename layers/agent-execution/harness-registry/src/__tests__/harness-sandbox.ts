/**
 * Test-support helper (development world — lives in `__tests__/`, never
 * imported by production code).
 *
 * Every real-binary harness test needs a session cwd that is not this
 * repository: a directory under it would let a spawned CLI's cwd-walk-up
 * find our AGENTS.md / .mcp.json / .agents / .claude and act on
 * them. `os.tmpdir()` is always outside any repository this process is
 * checked out in, so a `mkdtemp` there is a directory the spawned CLI's own
 * filesystem walk-up can never resolve back to hyperidle.
 *
 * @lore: sandbox cwd gap — HOME-scoped plugins load regardless of cwd (e.g. ~/.claude/plugins); this helper owns sandbox dir only
 */

import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import type { HarnessName } from "./require-harness.js";

const execFileAsync = promisify(execFile);

export interface HarnessSandbox {
	readonly path: string;
	/** Removes the sandbox directory, retrying past a transient post-exit ENOTEMPTY/EBUSY. */
	cleanup(): Promise<void>;
}

/** Creates a session sandbox under the OS temp dir, never inside this repo's git tree. */
export function createHarnessSandbox(prefix: string): HarnessSandbox {
	const path = mkdtempSync(join(tmpdir(), `${prefix}-`));
	return {
		path,
		async cleanup() {
			for (let attempt = 0; attempt < 5; attempt += 1) {
				try {
					rmSync(path, { recursive: true, force: true });
					return;
				} catch (err) {
					const code = (err as NodeJS.ErrnoException).code;
					if (code !== "ENOTEMPTY" && code !== "EBUSY") throw err;
					// @lore: sandbox cleanup — just-exited CLI harness can touch temp dir for a tick on macOS; retry rather than fail
					await new Promise((resolve) => setTimeout(resolve, 50 * (attempt + 1)));
				}
			}
			rmSync(path, { recursive: true, force: true });
		},
	};
}

/** Writes the sandbox files CLAUDE_CLI_CONFIG's args reference (--mcp-config, --settings). */
export function provisionClaudeSandbox(sandboxPath: string): void {
	// --mcp-config .mcp.json: dead URL is fine; claude marks it pending and proceeds.
	writeFileSync(
		join(sandboxPath, ".mcp.json"),
		JSON.stringify({
			mcpServers: { hyperidle: { type: "http", url: "http://localhost:9/api/mcp/x" } },
		}),
		"utf-8",
	);
	// --settings .claude/settings.json: empty object = no Stop hook → no re-prompt loop.
	mkdirSync(join(sandboxPath, ".claude"), { recursive: true });
	writeFileSync(join(sandboxPath, ".claude", "settings.json"), JSON.stringify({}), "utf-8");
}

// ── Auth probes ───────────────────────────────────────────────────────────────
//
// A harness binary can be on PATH (requireHarness passes) but not logged in.
// These probes answer that separately, and requireHarnessAuthed below turns a
// "not logged in" into the same hard-fail requireHarness uses for "not
// installed" — never a skip. One probe per harness, used by every real-binary
// test file so the login-detection logic exists exactly once.

async function claudeAuthed(): Promise<boolean> {
	try {
		const { stdout } = await execFileAsync("claude", ["auth", "status"], { timeout: 10_000 });
		const parsed = JSON.parse(stdout.trim()) as { loggedIn?: boolean };
		return parsed.loggedIn === true;
	} catch {
		return false;
	}
}

async function codexAuthed(): Promise<boolean> {
	try {
		const { stdout, stderr } = await execFileAsync("codex", ["login", "status"], {
			timeout: 10_000,
		});
		return (stdout + stderr).trim().startsWith("Logged in");
	} catch {
		return false;
	}
}

const AUTH_CHECK: Record<HarnessName, () => Promise<boolean>> = {
	claude: claudeAuthed,
	codex: codexAuthed,
};

const LOGIN_HINT: Record<HarnessName, string> = {
	claude: "run `claude auth status` / sign in via the app",
	codex: "run `codex login`",
};

/** True iff the named harness is both on PATH and logged in / credentialed. */
export function isHarnessAuthed(name: HarnessName): Promise<boolean> {
	return AUTH_CHECK[name]();
}

/**
 * Throws (never skips) when a harness binary is on PATH but not authenticated.
 * Pairs with `requireHarness` (which checks PATH only) so a missing credential
 * hard-fails the run exactly like a missing binary does.
 */
export async function requireHarnessAuthed(name: HarnessName, context?: string): Promise<void> {
	if (await isHarnessAuthed(name)) return;
	throw new Error(
		`${name} is on PATH but not authenticated (${LOGIN_HINT[name]})` +
			`${context ? ` — ${context}` : ""}. Never skip to green.`,
	);
}

/**
 * A copy of the current environment with every Claude-Code session-detection
 * var cleared, so a real-binary test spawned from inside an agent session
 * (this repo's own CI runner, a developer's Claude Code terminal, etc.) never
 * trips a harness's own nested-session guard.
 */
export function buildCleanEnv(): Record<string, string> {
	const env: Record<string, string> = {};
	for (const [k, v] of Object.entries(process.env)) {
		if (v !== undefined) env[k] = v;
	}
	const ccVars = [
		"CLAUDECODE",
		"CLAUDE_CODE_ENTRYPOINT",
		"CLAUDE_CODE_EXECPATH",
		"CLAUDE_CODE_SESSION_ID",
		"AI_AGENT",
		"CLAUDE_EFFORT",
		"CLAUDE_CODE_SIMPLE",
		"CLAUDE_CODE_SAFE_MODE",
	];
	for (const v of ccVars) env[v] = "";
	return env;
}

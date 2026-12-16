/**
 * Per-harness return-enforcement hook provisioning. Writes the hook artifact
 * appropriate to the harness's declared channel, called at sandbox setup time (BEFORE startSession).
 */

import * as fs from "node:fs";
import * as path from "node:path";
import type { ReturnEnforcementChannel } from "@hyperidle/harness-capability";

interface ReturnHookOptions {
	readonly sandboxPath: string;
	readonly channel: ReturnEnforcementChannel;
	readonly bridgeToken: string;
	readonly mcpUrl: string;
	readonly forceBudget: number;
}

/**
 * Provision the return-enforcement hook for the given channel. Idempotent.
 * @lore: workspace trust — must be established for file-based channels; Claude Code silently ignores hooks in untrusted workspaces; missing trust → forceCount=0
 */
function installReturnHook(opts: ReturnHookOptions): void {
	const { sandboxPath, channel, bridgeToken, mcpUrl } = opts;

	switch (channel) {
		case "settings-claude":
			provisionClaudeSettings(sandboxPath, bridgeToken, mcpUrl);
			break;

		case "settings-codex":
			// @lore: settings-codex — no file artifact; CodexAppServerAdapter checks bridge in-process; auth comes from CODEX_HOME (login-based, set at spawn)
			break;

		// No-op channels: enforcement is handled in-process or not at all.
		case "sdk-inprocess":
		case "soft-continue":
		case "none":
			// No file artifact written for these channels.
			break;
	}
}

// ── Private provisioning helpers ──────────────────────────────────────────────

/**
 * settings-claude: Write .claude/settings.json with a Stop hook.
 * @lore: claude settings hook — script: .claude/return-check.sh; settings.json references the path; exit-2+stderr; enableAllProjectMcpServers establishes trust
 */
function provisionClaudeSettings(sandboxPath: string, bridgeToken: string, mcpUrl: string): void {
	const claudeDir = path.join(sandboxPath, ".claude");
	fs.mkdirSync(claudeDir, { recursive: true });

	const scriptPath = path.join(claudeDir, "return-check.sh");
	const scriptContent = buildReturnCheckScript(bridgeToken, mcpUrl);
	fs.writeFileSync(scriptPath, scriptContent, { encoding: "utf-8", mode: 0o755 });

	// The command references only the script path (no shell chars in JSON). bridgeUrl is metadata (Claude Code ignores unknown fields).
	const settings = {
		enableAllProjectMcpServers: true,
		enabledMcpjsonServers: ["hyperidle"],
		hooks: {
			Stop: [
				{
					hooks: [
						{
							type: "command",
							command: ".claude/return-check.sh",
							bridgeUrl: mcpUrl,
						},
					],
				},
			],
		},
	};

	fs.writeFileSync(
		path.join(claudeDir, "settings.json"),
		JSON.stringify(settings, null, 2),
		"utf-8",
	);
}

/**
 * Build the Claude Code Stop hook script. Protocol: empty body → exit 0; forceMessage → stderr + exit 2.
 * Single-quoted shell strings prevent variable expansion (both values are server-minted hex/URL).
 */
function buildReturnCheckScript(bridgeToken: string, mcpUrl: string): string {
	return [
		"#!/bin/sh",
		"# HyperIdle return-enforcement hook (Claude Code) — auto-generated, do not edit.",
		`response=$(curl -s -X POST '${mcpUrl}/return-status' \\`,
		`  -H 'Authorization: Bearer ${bridgeToken}' \\`,
		`  -H 'Content-Type: application/json' -d '{}' 2>&1)`,
		'if [ -n "$response" ]; then',
		'  printf "%s\\n" "$response" >&2',
		"  exit 2",
		"fi",
	].join("\n");
}

export { installReturnHook };

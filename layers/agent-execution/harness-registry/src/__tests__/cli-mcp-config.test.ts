/**
 * T1 — Config-shape test for writeCliMcpConfig (AC5).
 *
 * Assert the per-session config writer produces the correct dialect for codex:
 *
 *   codex:    -c flags carry [mcp_servers.hyperidle] with
 *             url = "<mcpUrl>" and bearer_token_env_var = "HYPERIDLE_MCP_TOKEN";
 *             return value has tokenEnv.HYPERIDLE_MCP_TOKEN === token.
 *
 * IN CI / test:all — deterministic, no external binary.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { buildCodexPluginConfigArgs, writeHarnessMcpConfig } from "../cli-mcp-config.js";

const TEST_MCP_URL = "http://127.0.0.1:9999/api/mcp/test-token-abc123";
const TEST_TOKEN = "deadbeef1234567890abcdef1234567890abcdef1234567890abcdef12345678";

describe("writeHarnessMcpConfig", () => {
	let sandboxPath: string;

	beforeEach(() => {
		sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "t1-cli-mcp-config-"));
	});

	afterEach(() => {
		fs.rmSync(sandboxPath, { recursive: true, force: true });
	});

	// ── codex-toml dialect ────────────────────────────────────────────────────
	// Bridge config and trust declarations are passed as -c flags at spawn.
	// writeHarnessMcpConfig returns only tokenEnv; no file is written to disk.

	describe("codex-toml dialect", () => {
		test("returns tokenEnv with HYPERIDLE_MCP_TOKEN = token", () => {
			const { tokenEnv } = writeHarnessMcpConfig({
				dialect: "codex-toml",
				sandboxPath,
				mcpUrl: TEST_MCP_URL,
				token: TEST_TOKEN,
			});

			expect(tokenEnv?.HYPERIDLE_MCP_TOKEN).toBe(TEST_TOKEN);
		});

		test("does not write any file — bridge and trust passed as -c flags at spawn", () => {
			writeHarnessMcpConfig({
				dialect: "codex-toml",
				sandboxPath,
				mcpUrl: TEST_MCP_URL,
				token: TEST_TOKEN,
				trustedPaths: ["/some/trusted/path"],
			});

			expect(fs.readdirSync(sandboxPath)).toHaveLength(0);
		});
	});
});

// ---------------------------------------------------------------------------
// buildCodexPluginConfigArgs — -c flag args for plugin MCP servers
// ---------------------------------------------------------------------------

describe("buildCodexPluginConfigArgs", () => {
	test("returns empty array for empty servers list", () => {
		expect(buildCodexPluginConfigArgs([])).toEqual([]);
	});

	test("returns mcp_servers.<key>.command arg for a server with command", () => {
		const args = buildCodexPluginConfigArgs([
			{ key: "my-plugin", config: { command: "/usr/bin/node" } },
		]);

		expect(args).toContain('mcp_servers.my-plugin.command="/usr/bin/node"');
	});

	test("returns mcp_servers.<key>.args TOML array arg for a server with args", () => {
		const args = buildCodexPluginConfigArgs([
			{
				key: "my-plugin",
				config: { command: "/usr/bin/node", args: ["/opt/plugin/server.js", "--port", "3000"] },
			},
		]);

		expect(args).toContain(
			'mcp_servers.my-plugin.args=["/opt/plugin/server.js", "--port", "3000"]',
		);
	});

	test("returns mcp_servers.<key>.cwd arg when cwd is provided", () => {
		const args = buildCodexPluginConfigArgs([
			{ key: "my-plugin", config: { command: "/usr/bin/node", args: [], cwd: "/opt/plugin" } },
		]);

		expect(args).toContain('mcp_servers.my-plugin.cwd="/opt/plugin"');
	});

	test("carries a server's env as one inline table", () => {
		const args = buildCodexPluginConfigArgs([
			{
				key: "my-plugin",
				config: { command: "/usr/bin/node", env: { API_URL: "https://x", MODE: 'a"b' } },
			},
		]);

		expect(args).toContain('mcp_servers.my-plugin.env={API_URL="https://x", MODE="a\\"b"}');
	});

	test("returns args for multiple servers in order", () => {
		const args = buildCodexPluginConfigArgs([
			{ key: "plugin-a", config: { command: "/bin/a" } },
			{ key: "plugin-b", config: { command: "/bin/b" } },
		]);

		const aIdx = args.findIndex((a) => a.includes("plugin-a"));
		const bIdx = args.findIndex((a) => a.includes("plugin-b"));
		expect(aIdx).toBeGreaterThanOrEqual(0);
		expect(bIdx).toBeGreaterThanOrEqual(0);
		expect(aIdx).toBeLessThan(bIdx);
	});

	test("escapes double quotes in command value", () => {
		const args = buildCodexPluginConfigArgs([
			{ key: "p", config: { command: '/path/with"quote/bin' } },
		]);

		expect(args[0]).toContain('\\"');
		expect(args[0]).not.toContain('path/with"quote');
	});
});

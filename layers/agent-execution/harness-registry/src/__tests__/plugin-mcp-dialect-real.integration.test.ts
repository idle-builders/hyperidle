/**
 * Plugin stdio MCP dialect shape live-proof (codex-toml).
 *
 * Verifies that `codex mcp list` accepts the plugin server's `-c` arguments.
 *
 * Sanity-break: change `[mcp_servers.key]` to `[mcp_server.key]` (missing 's').
 * The codex test goes RED because `codex mcp list` shows no servers.
 *
 * HARNESS LANE: real binaries, zero stubs, no LLM calls.
 * Gate: requireHarness("codex") — hard-fail if absent.
 * Local-only: no CI job exists for this lane by design.
 */

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { buildCodexPluginConfigArgs } from "@hyperidle/harness-registry";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createHarnessSandbox, type HarnessSandbox } from "./harness-sandbox.js";
import { requireHarness } from "./require-harness.js";

// ---------------------------------------------------------------------------
// Minimal stdio MCP probe server script.
// Implements MCP 2024-11-05: initialize + tools/list (returns XPROBE_TOOL).
// ---------------------------------------------------------------------------

const PROBE_SERVER_SCRIPT = `#!/usr/bin/env node
// Minimal stdio MCP 2024-11-05 server: exposes XPROBE_TOOL
import { createInterface } from 'node:readline';
const rl = createInterface({ input: process.stdin });
function send(obj) { process.stdout.write(JSON.stringify(obj) + '\\n'); }
rl.on('line', (line) => {
  const raw = line.trim(); if (!raw) return;
  let req; try { req = JSON.parse(raw); } catch { return; }
  if (req.method === 'initialize') {
    send({ jsonrpc:'2.0', id:req.id, result:{
      protocolVersion:'2024-11-05',
      capabilities:{tools:{}},
      serverInfo:{name:'dialect-probe',version:'1.0.0'}
    }});
  } else if (req.method === 'initialized') {
    // notification — no response
  } else if (req.method === 'tools/list') {
    send({ jsonrpc:'2.0', id:req.id, result:{ tools:[{
      name:'XPROBE_TOOL',
      description:'MCP dialect probe tool',
      inputSchema:{type:'object',properties:{}}
    }]}});
  } else if (req.id != null) {
    send({ jsonrpc:'2.0', id:req.id, error:{code:-32601,message:'Method not found'}});
  }
});
`;

const NODE_BIN = "/opt/homebrew/opt/node@24/bin/node";

// ---------------------------------------------------------------------------
// Per-test sandbox state
// ---------------------------------------------------------------------------

let sandbox: HarnessSandbox;
let sandboxPath: string;
let probeServerScript: string;

beforeEach(() => {
	sandbox = createHarnessSandbox("plugin-mcp-dialect-probe");
	sandboxPath = sandbox.path;
	probeServerScript = path.join(sandboxPath, "probe-server.mjs");
	fs.writeFileSync(probeServerScript, PROBE_SERVER_SCRIPT, { mode: 0o755 });
});

afterEach(async () => {
	await sandbox.cleanup();
});

// ---------------------------------------------------------------------------
// codex-toml dialect
// ---------------------------------------------------------------------------

describe("codex-toml dialect", () => {
	it("buildCodexPluginConfigArgs produces -c args that codex mcp list accepts", () => {
		requireHarness("codex");

		const servers = [
			{
				key: "dialect-key",
				config: { command: NODE_BIN, args: [probeServerScript] },
			},
		];

		const cArgs = buildCodexPluginConfigArgs(servers);
		expect(cArgs.length).toBeGreaterThan(0);

		// Build interleaved -c flags.
		const cliFlags: string[] = [];
		for (const arg of cArgs) {
			cliFlags.push("-c", arg);
		}

		// Run `codex -c <each> mcp list` — the server must appear in output.
		const result = execFileSync("codex", [...cliFlags, "mcp", "list"], {
			env: { ...process.env },
			timeout: 15_000,
			encoding: "utf-8",
		});
		expect(result).toContain("dialect-key");
	});

	it("env and cwd fields in -c args are accepted by codex mcp list", () => {
		requireHarness("codex");

		const servers = [
			{
				key: "dialect-key-env",
				config: {
					command: NODE_BIN,
					args: [probeServerScript],
					env: { XPROBE_ENV_KEY: "xprobe-env-value" },
					cwd: sandboxPath,
				},
			},
		];

		const cArgs = buildCodexPluginConfigArgs(servers);

		// -c args must encode env and cwd fields.
		expect(cArgs.some((a) => a.includes("XPROBE_ENV_KEY"))).toBe(true);
		expect(cArgs.some((a) => a.includes("xprobe-env-value"))).toBe(true);
		expect(cArgs.some((a) => a.includes("cwd="))).toBe(true);

		// Build interleaved -c flags.
		const cliFlags: string[] = [];
		for (const arg of cArgs) {
			cliFlags.push("-c", arg);
		}

		// Run `codex -c <each> mcp list` — the server must appear.
		const result = execFileSync("codex", [...cliFlags, "mcp", "list"], {
			env: { ...process.env },
			timeout: 15_000,
			encoding: "utf-8",
		});
		expect(result).toContain("dialect-key-env");
	});
});

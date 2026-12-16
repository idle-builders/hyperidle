/** The MCP bridge URL written into agent config files is served by the runner's own bridge. */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bootAgentExecution } from "@hyperidle/agent-execution";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { resolveFreePort, startRunner } from "../index.js";

let tempDataDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-mcp-url-"));
});

afterEach(() => {
	fs.rmSync(tempDataDir, { recursive: true, force: true });
});

describe("runner MCP bridge URL", () => {
	test("the URL an agent is given reaches the runner's bridge, and so does its return-status hook", async () => {
		const mcpPort = await resolveFreePort();
		const execution = await bootAgentExecution({
			mcpBaseUrl: `http://127.0.0.1:${mcpPort}`,
			discoveryDeps: { run: async () => ({ stdout: "", stderr: "not found", exitCode: 1 }) },
			availabilityDeps: {
				whichFn: async () => {
					throw new Error("not found");
				},
			},
		});
		const runner = await startRunner({
			serverUrl: "http://unused.invalid",
			personKey: "unused-person-key",
			dataDir: tempDataDir,
			agentExecution: execution,
			mcpPort,
		});
		try {
			const { url, token } = await execution.adapters.harnessRuntime.openMcpBridge({
				sessionId: "mcp-url-test",
				toolRegistry: {
					definitions: [],
					invoke: async () => ({
						success: false as const,
						code: "NOT_FOUND" as const,
						error: "none",
					}),
					toClaudeToolSpecs: () => [],
				},
			});

			const initialize = await fetch(url, {
				method: "POST",
				headers: {
					"Content-Type": "application/json",
					Accept: "application/json, text/event-stream",
				},
				body: JSON.stringify({
					jsonrpc: "2.0",
					id: 1,
					method: "initialize",
					params: {
						protocolVersion: "2024-11-05",
						capabilities: {},
						clientInfo: { name: "test", version: "1" },
					},
				}),
			});
			const returnStatus = await fetch(`${url}/return-status`, {
				method: "POST",
				headers: { Authorization: `Bearer ${token}` },
			});
			expect(initialize.status).toBe(200);
			expect(initialize.headers.get("mcp-session-id")).toEqual(expect.any(String));
			expect(returnStatus.status).toBe(200);

			await execution.adapters.harnessRuntime.closeMcpBridge(token);
		} finally {
			await runner.stop();
		}
	}, 15_000);
});

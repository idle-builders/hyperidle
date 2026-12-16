/**
 * The production MCP bridge serves a whole multi-request session (initialize → list_tools →
 * call_tool), threading the `mcp-session-id` header across requests.
 */

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { serve } from "@hono/node-server";
import { err, ok, type RegisteredTool, type ToolRegistry } from "@hyperidle/harness-protocol";
import { toClaudeToolSpec, toRegistered } from "@hyperidle/tool-handlers";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { Hono } from "hono";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import z from "zod";
import type { EnforcementRegistry } from "../enforcement-registry.js";
import { createMcpToolBridge, type McpToolBridge } from "../mcp-tool-bridge.js";
import { createReturnEnforcement } from "../return-enforcement.js";

const createEnforcementRegistry = () => createReturnEnforcement();

/**
 * Inline commit_file proof-vehicle tool.
 */
const commitFileTool = toRegistered({
	name: "commit_file",
	description:
		"Write content to a file in the session sandbox. Overwrites the file if it already exists.",
	inputSchema: z.object({
		path: z.string().min(1),
		content: z.string(),
	}),
	handler: async (args: { path: string; content: string }, ctx) => {
		const resolved = path.resolve(
			path.isAbsolute(args.path) ? args.path : path.join(ctx.sandboxPath, args.path),
		);
		const sandboxResolved = path.resolve(ctx.sandboxPath);
		if (!resolved.startsWith(sandboxResolved + path.sep) && resolved !== sandboxResolved) {
			return err("OUTSIDE_SANDBOX", `commit_file: path outside sandbox ${sandboxResolved}`);
		}
		try {
			fs.mkdirSync(path.dirname(resolved), { recursive: true });
			fs.writeFileSync(resolved, args.content, "utf-8");
		} catch (e) {
			return err("WRITE_FAILED", `commit_file: could not write: ${String(e)}`);
		}
		return ok({ written: resolved, bytes: Buffer.byteLength(args.content, "utf-8") });
	},
});

// ── Minimal one-tool registry for the proof vehicle ──────────────────────────
// Avoids a full buildToolRegistry (which needs a DB). commit_file is a pure
// disk-write tool with no DB dependency.

function buildMinimalRegistry(sandboxPath: string): ToolRegistry {
	const commitFileDef = commitFileTool;

	const definitions: readonly RegisteredTool[] = [commitFileDef];

	return {
		definitions,
		invoke: async (name: string, rawArgs: unknown) => {
			if (name !== "commit_file") {
				return err("NOT_FOUND", `Unknown tool: ${name}`);
			}
			const parsed = commitFileDef.inputSchema.safeParse(rawArgs ?? {});
			if (!parsed.success) {
				return err("INVALID_INPUT", parsed.error.message);
			}
			return commitFileDef.handler(parsed.data, {
				db: undefined!,
				eventBus: undefined!,
				agentId: "bridge-test",
				sessionId: "bridge-session",
				taskId: "bridge-task",
				sandboxPath,
				ingestion: undefined!,
			});
		},
		toClaudeToolSpecs: () => definitions.map((d) => toClaudeToolSpec(d)),
	};
}

// ── Test server helpers ───────────────────────────────────────────────────────

interface BridgeTestServer {
	readonly url: string;
	readonly bridgeRegistry: McpToolBridge;
	readonly enforcementReg: EnforcementRegistry;
	readonly bridge: { readonly token: string };
	close(): Promise<void>;
}

async function startBridgeServer(sandboxPath: string): Promise<BridgeTestServer> {
	const enforcementReg = createEnforcementRegistry();
	const bridgeRegistry = createMcpToolBridge({ enforcement: enforcementReg });
	const testSessionId = `bridge-session-${Math.random().toString(36).slice(2, 10)}`;

	const registry = buildMinimalRegistry(sandboxPath);
	// Production factory — this is the line under test.
	const bridge = await bridgeRegistry.open({ sessionId: testSessionId, registry });

	// Mount the production route (createMcpRoute) — no test-only overrides.
	const app = new Hono();
	const api = new Hono();
	const mcpRouter = bridgeRegistry.router;
	api.route("/", mcpRouter);
	app.route("/api", api);

	let resolvePort: (port: number) => void;
	const portPromise = new Promise<number>((resolve) => {
		resolvePort = resolve;
	});
	const server = serve({ fetch: app.fetch, port: 0 }, (info) => {
		resolvePort(info.port);
	});
	const port = await portPromise;
	const url = `http://127.0.0.1:${port}`;

	return {
		url,
		bridgeRegistry,
		enforcementReg,
		bridge,
		close: async () => {
			await bridgeRegistry.close(bridge.token);
			await new Promise<void>((resolve, reject) => {
				server.close((e) => (e ? reject(e) : resolve()));
			});
		},
	};
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe("production MCP bridge stateful session-capability", () => {
	let sandboxPath: string;
	let testServer: BridgeTestServer;

	beforeEach(async () => {
		sandboxPath = fs.mkdtempSync(path.join(os.tmpdir(), "bridge-mcp-"));
		testServer = await startBridgeServer(sandboxPath);
	});

	afterEach(async () => {
		await testServer.close();
		fs.rmSync(sandboxPath, { recursive: true, force: true });
	});

	test("multi-request session: initialize → list_tools → call_tool succeeds via mcp-session-id", async () => {
		// The SDK client carries the mcp-session-id header on every request after initialize.

		const mcpUrl = `${testServer.url}/api/mcp/${testServer.bridge.token}`;

		const transport = new StreamableHTTPClientTransport(new URL(mcpUrl));
		const client = new Client({ name: "bridge-test-client", version: "1.0" }, { capabilities: {} });

		await client.connect(transport);

		try {
			// listTools() issues a tools/list request (request 2).
			const toolsList = await client.listTools();

			// Assert: the production bridge is session-capable and returned the tool list.
			expect(toolsList.tools).toBeDefined();
			const toolNames = toolsList.tools.map((t) => t.name);

			// The minimal registry exposes commit_file.
			expect(toolNames).toContain("commit_file");

			// callTool() issues a tools/call request (request 3).
			const callResult = await client.callTool({
				name: "commit_file",
				arguments: { path: "bridge-proof.txt", content: "bridge-stateful-proof" },
			});

			// Assert: registry.invoke was called and returned a result.
			// The tool writes to sandboxPath/bridge-proof.txt.
			expect(callResult).toBeDefined();
			expect(callResult.content).toBeDefined();

			// Verify the file was written (proves the full call routed to registry.invoke).
			const proofFile = path.join(sandboxPath, "bridge-proof.txt");
			expect(fs.existsSync(proofFile)).toBe(true);
			expect(fs.readFileSync(proofFile, "utf-8")).toBe("bridge-stateful-proof");
		} finally {
			await client.close();
		}
	}, 30_000);

	test("a second client process can initialize the same bridge and call its tools", async () => {
		// A resumed or reconnected program is a new MCP client: it must get a fresh session
		// on the run's bridge, not "Server already initialized".
		const mcpUrl = `${testServer.url}/api/mcp/${testServer.bridge.token}`;
		const first = new Client({ name: "first-process", version: "1.0" }, { capabilities: {} });
		await first.connect(new StreamableHTTPClientTransport(new URL(mcpUrl)));
		const second = new Client({ name: "second-process", version: "1.0" }, { capabilities: {} });
		try {
			await second.connect(new StreamableHTTPClientTransport(new URL(mcpUrl)));
			const tools = await second.listTools();
			expect(tools.tools.map((t) => t.name)).toContain("commit_file");
			await second.callTool({
				name: "commit_file",
				arguments: { path: "second.txt", content: "from-second-process" },
			});
			expect(fs.readFileSync(path.join(sandboxPath, "second.txt"), "utf-8")).toBe(
				"from-second-process",
			);
		} finally {
			await second.close();
			await first.close();
		}
	}, 30_000);

	test("POST without mcp-session-id header after initialize is rejected with 400 or 404", async () => {
		// Proves the session gate is real: a request without the header is refused.

		const mcpUrl = `${testServer.url}/api/mcp/${testServer.bridge.token}`;

		// Step 1: Initialize to get a valid session id.
		const initResponse = await fetch(mcpUrl, {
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
					clientInfo: { name: "bridge-sanity-break", version: "1.0" },
				},
			}),
		});

		// Step 2: Issue a tools/list WITHOUT the mcp-session-id header.
		const listWithoutSessionId = await fetch(mcpUrl, {
			method: "POST",
			headers: {
				"Content-Type": "application/json",
				Accept: "application/json, text/event-stream",
				// Intentionally NO mcp-session-id header.
			},
			body: JSON.stringify({
				jsonrpc: "2.0",
				id: 2,
				method: "tools/list",
				params: {},
			}),
		});

		// The session gate must reject this request.
		// 400 = "Server not initialized" or "Mcp-Session-Id header is required"
		// 404 = "Session not found"
		// 200 = NOT acceptable (means the gate is absent — vacuous green)
		expect([400, 404]).toContain(listWithoutSessionId.status);

		// Consume the init response body to avoid resource leaks.
		await initResponse.body?.cancel();
	}, 30_000);
});

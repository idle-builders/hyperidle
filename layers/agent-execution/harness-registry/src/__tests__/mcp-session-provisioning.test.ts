/**
 * AU31 §2.7/§3.1 sites 12,14 (B1): session-scoped MCP dial — `bridge.open`
 * now returns the `/api/mcp/<token>` URL directly (Row 14 MERGE: URL folded
 * into `McpToolBridge.open`; `openMcpBridgeSession` deleted).
 */

import type { ToolRegistry } from "@hyperidle/harness-protocol";
import { describe, expect, it } from "vitest";
import { createMcpToolBridge } from "../mcp/index.js";

const registry: ToolRegistry = {
	definitions: [],
	invoke: async () => ({ success: false, code: "NOT_FOUND", error: "none" }),
	toClaudeToolSpecs: () => [],
};

const BASE_URL = "http://localhost:3001";
const initializeHeaders = {
	Accept: "application/json, text/event-stream",
	"Content-Type": "application/json",
};
const initializeBody = JSON.stringify({
	jsonrpc: "2.0",
	id: 1,
	method: "initialize",
	params: {
		protocolVersion: "2025-03-26",
		capabilities: {},
		clientInfo: { name: "test", version: "1" },
	},
});

describe("bridge.open", () => {
	it("spells the /api/mcp/<token> URL and leaves the token live on the bridge router", async () => {
		const bridge = createMcpToolBridge({ baseUrl: BASE_URL });
		const { token, url } = await bridge.open({
			sessionId: "session-1",
			registry,
		});

		expect(url).toBe(`${BASE_URL}/api/mcp/${token}`);

		// The token is live on the bridge's own router — proves this call really
		// opened the bridge, not merely computed a token-shaped string.
		const live = await bridge.router.request(`/mcp/${token}`, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: "{}",
		});
		expect(live.status).not.toBe(401);
	});

	it("gives each session its own token on the same bridge", async () => {
		const bridge = createMcpToolBridge({ baseUrl: BASE_URL });
		const first = await bridge.open({ sessionId: "session-2a", registry });
		const second = await bridge.open({ sessionId: "session-2b", registry });

		expect(first.token).not.toBe(second.token);
		expect(first.url).not.toBe(second.url);
	});
});

describe("bridge.close", () => {
	it("closes both clients' event streams without affecting another run", async () => {
		const bridge = createMcpToolBridge();
		const { token } = await bridge.open({ sessionId: "run", registry });
		const other = await bridge.open({ sessionId: "other-run", registry });
		const streams = [];
		try {
			for (const runToken of [token, token, other.token]) {
				const initialized = await bridge.router.request(`/mcp/${runToken}`, {
					method: "POST",
					headers: initializeHeaders,
					body: initializeBody,
				});
				await initialized.text();
				const id = initialized.headers.get("mcp-session-id") ?? "";
				const headers = { Accept: "text/event-stream", "mcp-session-id": id };
				const stream = await bridge.router.request(`/mcp/${runToken}`, { headers });
				expect(stream.status).toBe(200);
				streams.push({ headers, stream });
			}
			const [first, second, third] = streams;
			if (!(first && second && third)) throw new Error("Expected three live streams");
			const wrongRun = await bridge.router.request(`/mcp/${token}`, { headers: third.headers });
			expect(wrongRun.status).toBe(404);
			await bridge.close(token);
			expect(await first.stream.text()).toBe("");
			expect(await second.stream.text()).toBe("");
			const stillOpen = await bridge.router.request(`/mcp/${other.token}`, {
				headers: third.headers,
			});
			expect(stillOpen.status).toBe(409);
		} finally {
			await bridge.close(token);
			await bridge.close(other.token);
		}
	});

	it("rejects an initialization whose request body finishes after the run closes", async () => {
		const bridge = createMcpToolBridge();
		const { token } = await bridge.open({ sessionId: "closing-run", registry });
		let bodyController!: ReadableStreamDefaultController<Uint8Array>;
		let markReading!: () => void;
		const started = new Promise<void>((resolve) => {
			markReading = resolve;
		});
		const body = new ReadableStream<Uint8Array>(
			{
				start(controller) {
					bodyController = controller;
				},
				pull: markReading,
			},
			{ highWaterMark: 0 },
		);
		const init = { method: "POST", headers: initializeHeaders, body, duplex: "half" };
		const pending = bridge.router.request(new Request(`http://localhost/mcp/${token}`, init));
		await started;
		await bridge.close(token);
		bodyController.enqueue(new TextEncoder().encode(initializeBody));
		bodyController.close();
		const response = await pending;
		await response.text();
		expect(response.status).toBe(404);
	});

	it("revokes the token on the same bridge instance", async () => {
		const bridge = createMcpToolBridge({ baseUrl: BASE_URL });
		const { token } = await bridge.open({ sessionId: "session-3", registry });

		await bridge.close(token);

		const revoked = await bridge.router.request(`/mcp/${token}`, { method: "POST" });
		expect(revoked.status).toBe(401);
	});
});

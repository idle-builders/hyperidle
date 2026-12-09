import { err, ok } from "@hyperidle/harness-protocol";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { CallToolResultSchema, TextContentSchema } from "@modelcontextprotocol/sdk/types.js";
import { Hono } from "hono";
import { expect, test, vi } from "vitest";
import z from "zod";
import { createMcpToolBridge } from "../mcp/index.js";

test.each([
	{
		name: "failed",
		result: err("no_body", "A message needs text or an attachment."),
		payload: { code: "no_body", error: "A message needs text or an attachment." },
		calls: [],
	},
	{
		name: "successful",
		result: ok({ sent: true }),
		payload: { sent: true },
		calls: [[{ toolName: "send_message", args: {} }]],
	},
])(
	"reports only successful calls from both clients after a $name tool result",
	async ({ result, payload, calls }) => {
		const onToolCall = vi.fn();
		const handler = async () => result;
		const bridge = createMcpToolBridge({ baseUrl: "http://localhost" });
		const { token, url } = await bridge.open({
			sessionId: "test-session",
			registry: {
				definitions: [
					{
						name: "send_message",
						description: "Send a message",
						inputSchema: z.object({}),
						handler,
					},
				],
				invoke: handler,
				toClaudeToolSpecs: () => [],
			},
			onToolCall,
		});
		const app = new Hono();
		app.route("/api", bridge.router);
		const clients = ["first", "reconnected"].map((name) => new Client({ name, version: "1.0" }));
		try {
			for (const client of clients) {
				await client.connect(
					new StreamableHTTPClientTransport(new URL(url), {
						fetch: async (url, init) => app.request(url, init),
					}),
				);
				const response = CallToolResultSchema.parse(
					await client.callTool({ name: "send_message", arguments: {} }),
				);

				expect(response.isError ?? false).toBe(!result.success);
				expect(JSON.parse(TextContentSchema.parse(response.content[0]).text)).toEqual(payload);
			}
			expect(onToolCall.mock.calls).toEqual([...calls, ...calls]);
		} finally {
			await Promise.all(clients.map((client) => client.close()));
			await bridge.close(token);
		}
	},
);

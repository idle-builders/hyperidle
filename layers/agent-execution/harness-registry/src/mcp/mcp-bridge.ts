import * as crypto from "node:crypto";
import type { ToolRegistry, ToolResult } from "@hyperidle/harness-protocol";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { WebStandardStreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/webStandardStreamableHttp.js";
import type { AnySchema as McpAnySchema } from "@modelcontextprotocol/sdk/server/zod-compat.js";
import type { CallToolResult } from "@modelcontextprotocol/sdk/types.js";

// @lore: asMcpInputSchema — brand-only cast between the SDK AnySchema type and our zod schemas; same validation, no wire change
function asMcpInputSchema(schema: unknown): McpAnySchema {
	return schema as McpAnySchema;
}

/**
 * A live MCP bridge instance for a single agent session.
 * 64-char hex path-token = auth + routing key. Each client that initializes gets its own
 * McpServer + transport, routed afterwards by the `mcp-session-id` header.
 */
interface McpSession {
	readonly token: string;
	readonly sessionId: string;
	handleRequest(request: Request): Promise<Response>;
	close(): Promise<void>;
}

interface CreateMcpSessionOptions<TDb = unknown> {
	readonly sessionId: string;
	readonly registry: ToolRegistry<TDb>;
	readonly onToolCall?: (call: { toolName: string; args: unknown }) => void;
}

/** Error body is JSON-stringified so the harness can parse the machine-readable `code` field. */
function formatToolResult(result: ToolResult): CallToolResult {
	if (result.success) {
		return {
			content: [{ type: "text", text: JSON.stringify(result.data) }],
		};
	}

	return {
		content: [
			{
				type: "text",
				text: JSON.stringify({ error: result.error, code: result.code }),
			},
		],
		isError: true,
	};
}

// @lore: createMcpSession transport — stateful (sessionIdGenerator) required; CLI clients use separate HTTP requests per call; stateless throws "cannot reuse"
// @lore: createMcpSession per-client — a resumed program re-initializes on the same token; one shared transport refuses it and the run loses its tools
// @lore: createMcpSession double-validation — MCP SDK validates (Zod); registry.invoke() validates and enforces auth (FORBIDDEN cross-role); bypass skips auth
export function createMcpSession<TDb = unknown>(options: CreateMcpSessionOptions<TDb>): McpSession {
	const { sessionId } = options;

	const token = crypto.randomBytes(32).toString("hex");
	const servers = new Set<McpServer>();
	const transports = new Map<string, WebStandardStreamableHTTPServerTransport>();

	async function initializeClient(request: Request): Promise<Response> {
		const mcpServer = buildMcpServer(options);
		const transport = new WebStandardStreamableHTTPServerTransport({
			sessionIdGenerator: () => crypto.randomUUID(),
			onsessioninitialized: (id) => {
				transports.set(id, transport);
			},
		});
		transport.onclose = () => {
			servers.delete(mcpServer);
			if (transport.sessionId) transports.delete(transport.sessionId);
		};
		// Track the server before the SDK reads the initialize body, which can overlap run teardown.
		servers.add(mcpServer);
		let initialized = false;
		try {
			await mcpServer.connect(transport);
			const response = await transport.handleRequest(request);
			initialized = response.ok && transport.sessionId !== undefined;
			return response;
		} finally {
			if (!initialized) await mcpServer.close();
		}
	}

	return {
		token,
		sessionId,
		handleRequest(request) {
			const clientId = request.headers.get("mcp-session-id");
			if (clientId) {
				const transport = transports.get(clientId);
				if (transport) return transport.handleRequest(request);
				return Promise.resolve(
					Response.json(
						{ jsonrpc: "2.0", error: { code: -32001, message: "Session not found" }, id: null },
						{ status: 404 },
					),
				);
			}
			// No client id: an initialize from a new client (anything else is refused by the fresh transport).
			return initializeClient(request);
		},
		async close() {
			const closing = [...servers];
			servers.clear();
			transports.clear();
			await Promise.allSettled(closing.map((server) => server.close()));
		},
	};
}

function buildMcpServer<TDb>(options: CreateMcpSessionOptions<TDb>): McpServer {
	const { registry } = options;
	const mcpServer = new McpServer(
		{ name: "hyperidle", version: "0.0.1" },
		{ capabilities: { tools: {} } },
	);

	for (const def of registry.definitions) {
		mcpServer.registerTool(
			def.name,
			{
				description: def.description,
				inputSchema: asMcpInputSchema(def.inputSchema),
			},
			async (args: unknown) => {
				const result = await registry.invoke(def.name, args);
				// @lore: onToolCall — the return gate treats this callback as proof the action succeeded
				if (result.success) {
					options.onToolCall?.({ toolName: def.name, args });
				}
				return formatToolResult(result);
			},
		);
	}
	return mcpServer;
}

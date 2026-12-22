import { EventBus } from "@hyperidle/event-bus";
import type { ToolContext, ToolRegistry } from "@hyperidle/harness-protocol";
import { createMcpToolBridge } from "@hyperidle/harness-registry/mcp";
import { buildToolRegistry } from "@hyperidle/tool-handlers";
import { actionsAsTools } from "../__testing__/actions-test-tools.js";
import { describe, expect, test } from "../__testing__/test-fixtures.js";
import { buildCoreActions } from "../actions/compose.js";

describe("MCP session custody", () => {
	test("opens a production tool registry and preserves result codes", async ({ db }) => {
		// A session's tool registry is the composed action list's own tool
		// projection — no separate hand-written management catalog.
		const definitions = actionsAsTools(buildCoreActions({}));
		const context: ToolContext<typeof db> = {
			db,
			eventBus: new EventBus(),
			agentId: "mcp-role-agent",
			sessionId: "mcp-role-session",
			taskId: "mcp-role-task",
			sandboxPath: "/tmp/mcp-role-session",
			ingestion: { dispose() {} },
		};
		const registry = buildToolRegistry(definitions, context, {});
		expect(registry.definitions.some(({ name }) => name === "search_users")).toBe(true);
		await expect(registry.invoke("search_users", {})).resolves.toMatchObject({
			success: true,
		});
		await expect(registry.invoke("read_thread_window", {})).resolves.toMatchObject({
			success: false,
			code: "NOT_FOUND",
		});
		await expect(registry.invoke("read_message", {})).resolves.toMatchObject({
			success: false,
			code: "NOT_FOUND",
		});

		const bridge = createMcpToolBridge();
		const { token } = await bridge.open({
			sessionId: context.sessionId,
			registry: registry as ToolRegistry,
		});
		const delegated = await bridge.router.request(`/mcp/${token}`, { method: "POST" });
		expect(delegated.status).not.toBe(401);
		await bridge.close(token);
		expect((await bridge.router.request(`/mcp/${token}`, { method: "POST" })).status).toBe(401);
	});
});

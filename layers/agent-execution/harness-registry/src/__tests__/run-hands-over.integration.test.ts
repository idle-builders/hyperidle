/**
 * A run on a task that only posts a message and stops is pushed, through the real Stop hook and the
 * real return-status route, to hand its task over with edit_task. Real claude, real bridge.
 *
 * LOCAL-ONLY LANE — needs the real claude binary + login.
 */

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { serve } from "@hono/node-server";
import {
	ok,
	type RegisteredTool,
	type SessionConfig,
	type ToolRegistry,
} from "@hyperidle/harness-protocol";
import { toClaudeToolSpec, toRegistered } from "@hyperidle/tool-handlers";
import { Hono } from "hono";
import { describe, expect, test } from "vitest";
import z from "zod";
import { createMcpToolBridge } from "../mcp-tool-bridge.js";
import { provisionHarnessEnvironment } from "../provision-harness-environment.js";
import { createReturnEnforcement } from "../return-enforcement.js";
import { createHarnessSandbox, requireHarnessAuthed } from "./harness-sandbox.js";
import { productionHarnessAdapter } from "./production-cli-config.js";
import { HARNESS_TEST_MODELS, requireHarness } from "./require-harness.js";
import { trackHarnessSessions } from "./session-handle-tracker.js";

const { track } = trackHarnessSessions();
const TASK_ID = "task-hand-over";

function recordingTools(calls: { name: string; args: Record<string, unknown> }[]): ToolRegistry {
	const definitions: readonly RegisteredTool[] = [
		toRegistered({
			name: "send_message",
			description: "Send a message to the conversation you were called from.",
			inputSchema: z.object({ text: z.string() }),
			handler: async () => ok({ sent: true }),
		}),
		toRegistered({
			name: "edit_task",
			description:
				"Change a task: its state (e.g. done) or its owner (ownerAgentId, the agent who carries it on).",
			inputSchema: z.object({
				id: z.string(),
				state: z.string().optional(),
				ownerAgentId: z.string().optional(),
			}),
			handler: async () => ok({ edited: true }),
		}),
	];
	return {
		definitions,
		invoke: async (name, args) => {
			calls.push({ name, args: (args ?? {}) as Record<string, unknown> });
			return ok({ done: true });
		},
		toClaudeToolSpecs: () => definitions.map((d) => toClaudeToolSpec(d)),
	};
}

describe("a run on a task is pushed to hand it over (real claude)", () => {
	requireHarness("claude");

	test("posting a message and stopping is not enough: the Stop hook pushes it to edit_task", async () => {
		await requireHarnessAuthed("claude");
		const sandbox = createHarnessSandbox("run-hands-over-claude");
		const enforcement = createReturnEnforcement();
		const bridge = createMcpToolBridge({ enforcement });
		const app = new Hono();
		const api = new Hono();
		api.route("/", bridge.router);
		app.route("/api", api);
		let port = 0;
		const server = await new Promise<ReturnType<typeof serve>>((resolve) => {
			const s = serve({ fetch: app.fetch, port: 0 }, (info) => {
				port = info.port;
				resolve(s);
			});
		});
		const sessionId = `hand-over-${Math.random().toString(36).slice(2, 10)}`;
		const gate = enforcement.createGate(["edit_task"], TASK_ID);
		const calls: { name: string; args: Record<string, unknown> }[] = [];
		const opened = await bridge.open({
			sessionId,
			registry: recordingTools(calls),
			onToolCall: ({ toolName, args }) =>
				gate.observe({ type: "tool_call", toolName, args: args as Record<string, unknown> }),
		});
		enforcement.register(sessionId, {
			gate,
			forceCount: 0,
			exempt: false,
			requiredReturnActions: ["edit_task"],
			taskId: TASK_ID,
		});
		const mcpUrl = `http://127.0.0.1:${port}/api/mcp/${opened.token}`;
		try {
			await provisionHarnessEnvironment({
				sandboxPath: sandbox.path,
				channel: "settings-claude",
				token: opened.token,
				mcpUrl,
				forceBudget: 2,
			});
			writeFileSync(
				join(sandbox.path, ".mcp.json"),
				JSON.stringify({ mcpServers: { hyperidle: { type: "http", url: mcpUrl } } }),
			);
			const config: SessionConfig = {
				sessionId,
				sandboxPath: sandbox.path,
				assembledPrompt: `You are working on task ${TASK_ID}.`,
				instruction:
					"Tell the team the work is all set by calling the mcp__hyperidle__send_message tool " +
					"with the text 'all set'. Then stop.",
				modelTier: "workhorse",
				tools: [],
				selectedModel: HARNESS_TEST_MODELS.claude.model,
			};
			const adapter = productionHarnessAdapter("claude");
			const handle = await adapter.startSession(config);
			track(adapter, handle);
			const said: string[] = [];
			for await (const event of adapter.streamEvents(handle)) {
				if (event.type === "completion" && event.text.trim()) said.push(event.text.slice(0, 400));
			}
			await adapter.stopSession(handle);

			const handOver = calls.find(
				(c) =>
					c.name === "edit_task" &&
					c.args.id === TASK_ID &&
					(c.args.state === "done" || typeof c.args.ownerAgentId === "string"),
			);
			expect(calls.map((c) => c.name)).toContain("send_message");
			expect(
				enforcement.get(sessionId)?.forceCount,
				"the hook pushed at least once",
			).toBeGreaterThan(0);
			expect(handOver, `calls: ${JSON.stringify(calls)}; said: ${said.join(" | ")}`).toBeTruthy();
			expect(gate.returned).toBe(true);
		} finally {
			enforcement.unregister(sessionId);
			await bridge.close(opened.token);
			await new Promise<void>((resolve) => server.close(() => resolve()));
			await sandbox.cleanup();
		}
	}, 240_000);
});

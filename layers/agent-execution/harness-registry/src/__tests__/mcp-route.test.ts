import type { ToolRegistry } from "@hyperidle/harness-protocol";
import { describe, expect, it } from "vitest";
import { createMcpToolBridge } from "../mcp/index.js";
import { createReturnEnforcement } from "../return-enforcement.js";

const registry: ToolRegistry = {
	definitions: [],
	invoke: async () => ({ success: false, code: "NOT_FOUND", error: "none" }),
	toClaudeToolSpecs: () => [],
};

describe("MCP public route", () => {
	it("rejects unknown tokens for every supported HTTP method", async () => {
		const bridge = createMcpToolBridge();
		for (const method of ["GET", "POST", "DELETE"]) {
			const response = await bridge.router.request("/mcp/unknown", { method });
			expect(response.status).toBe(401);
		}
	});

	it("delegates distinct path tokens and only revokes the one closed", async () => {
		const bridge = createMcpToolBridge();
		const one = await bridge.open({ sessionId: "one", registry });
		const two = await bridge.open({ sessionId: "two", registry });
		expect(one.token).toMatch(/^[a-f0-9]{64}$/);
		expect(two.token).toMatch(/^[a-f0-9]{64}$/);
		expect(one.token).not.toBe(two.token);

		const request = (token: string) =>
			bridge.router.request(`/mcp/${token}`, {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: "{}",
			});
		expect((await request(one.token)).status).not.toBe(401);
		await bridge.close(one.token);
		expect((await request(one.token)).status).toBe(401);
		expect((await request(two.token)).status).not.toBe(401);
		await bridge.close(two.token);
	});

	it("requires an exact bearer credential for return-status", async () => {
		const enforcement = createReturnEnforcement();
		const bridge = createMcpToolBridge({ enforcement });
		const { token } = await bridge.open({ sessionId: "auth-session", registry });

		for (const authorization of [
			`Basic ${token}`,
			`Bearer prefix-${token}`,
			`Bearer ${token}-suffix`,
			`bearer ${token}`,
		]) {
			const response = await bridge.router.request(`/mcp/${token}/return-status`, {
				method: "POST",
				headers: { authorization },
			});
			expect(response.status).toBe(401);
		}

		await bridge.close(token);
	});

	it("rejects an unknown return-status token even when bearer and URL match", async () => {
		const bridge = createMcpToolBridge({
			enforcement: createReturnEnforcement(),
		});
		const token = "unknown-token";
		const response = await bridge.router.request(`/mcp/${token}/return-status`, {
			method: "POST",
			headers: { authorization: `Bearer ${token}` },
		});

		expect(response.status).toBe(401);
	});

	it("revokes return-status authorization before idempotent close completes", async () => {
		const enforcement = createReturnEnforcement();
		const bridge = createMcpToolBridge({ enforcement });
		const sessionId = "lifecycle-session";
		const { token } = await bridge.open({ sessionId, registry });
		enforcement.register(sessionId, { gate: { returned: false }, forceCount: 0, exempt: false });

		await bridge.close(token);
		await expect(bridge.close(token)).resolves.toBeUndefined();

		const response = await bridge.router.request(`/mcp/${token}/return-status`, {
			method: "POST",
			headers: { authorization: `Bearer ${token}` },
		});
		expect(response.status).toBe(401);
		expect(await response.text()).toBe("Unauthorized");
		expect(enforcement.get(sessionId)?.forceCount).toBe(0);
	});

	// ── requiredReturnActions-aware return-status ──

	it("forceMessage names 'reply' (not the trio) when the session's registered entry requires ['reply']", async () => {
		const enforcement = createReturnEnforcement();
		const bridge = createMcpToolBridge({ enforcement });
		const { token } = await bridge.open({ sessionId: "required-reply-session", registry });
		enforcement.register("required-reply-session", {
			gate: { returned: false },
			forceCount: 0,
			exempt: false,
			requiredReturnActions: ["reply"],
		});

		const response = await bridge.router.request(`/mcp/${token}/return-status`, {
			method: "POST",
			headers: { authorization: `Bearer ${token}` },
		});
		const body = await response.text();

		expect(response.status).toBe(200);
		expect(body).toContain("reply");
		expect(body).not.toContain("submit_review");

		await bridge.close(token);
	});
});

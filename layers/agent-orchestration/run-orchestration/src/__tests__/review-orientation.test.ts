/**
 * reviewOrientation renders tool names with the harness's literal form —
 * send_message and edit_task differ per adapter type (MCP namespace or bare name).
 */

import { describe, expect, it } from "vitest";
import { reviewOrientation } from "../provisioner.js";

describe("reviewOrientation — tool names are harness-literal", () => {
	it("uses the MCP-namespaced names for claude-code adapters", () => {
		const text = reviewOrientation("mcp__hyperidle__send_message", "mcp__hyperidle__edit_task");
		expect(text).toContain("`mcp__hyperidle__send_message`");
		expect(text).toContain("`mcp__hyperidle__edit_task`");
	});

	it("uses bare names for adapters with no renaming", () => {
		const text = reviewOrientation("send_message", "edit_task");
		expect(text).toContain("`send_message`");
		expect(text).toContain("`edit_task`");
	});
});

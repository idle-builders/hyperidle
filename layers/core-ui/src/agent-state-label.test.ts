import { describe, expect, test } from "vitest";
import { agentStateLabel } from "./agent-state-label.js";

describe("agentStateLabel", () => {
	test.each([
		{
			label: "agent with running session → Working",
			params: { agent: true, paused: false, hasSessions: true, isMe: false },
			expected: "Working",
		},
		{
			label: "agent with no session → Idle",
			params: { agent: true, paused: false, hasSessions: false, isMe: false },
			expected: "Idle",
		},
		{
			label: "paused agent → Paused (even with sessions)",
			params: { agent: true, paused: true, hasSessions: true, isMe: false },
			expected: "Paused",
		},
		{
			label: "not an agent, is me → You",
			params: { agent: false, paused: false, hasSessions: false, isMe: true },
			expected: "You",
		},
		{
			label: "not an agent, not me → Person",
			params: { agent: false, paused: false, hasSessions: false, isMe: false },
			expected: "Person",
		},
	])("$label", ({ params, expected }) => {
		expect(agentStateLabel(params)).toBe(expected);
	});
});

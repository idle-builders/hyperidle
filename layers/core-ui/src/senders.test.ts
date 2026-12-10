/** How a thread tells its senders apart, runs above all. */
import { describe, expect, test } from "vitest";
import { senderLooks } from "./senders";

const people = new Map([
	["finn", { name: "Finn Olsen", human: true }],
	[
		"c1",
		{ name: "Claude for Finn", human: false, run: true, program: "claude", status: "retired" },
	],
	["x1", { name: "Codex for Finn", human: false, run: true, program: "codex", status: "active" }],
	[
		"c2",
		{
			name: "Claude for Finn",
			human: false,
			run: true,
			program: "claude",
			status: "active",
			discipline: "design",
		},
	],
]);

describe("senderLooks", () => {
	test("runs of one name are numbered by when they first spoke, with their discipline and whether they ended", () => {
		const look = senderLooks(["finn", "c1", "x1", "finn", "c2", "c1"], people, "finn");
		expect(
			["finn", "c1", "x1", "c2"].map((id) => {
				const l = look(id);
				return [l.who, l.name, l.about];
			}),
		).toEqual([
			["FO", "You", ""],
			["CL", "Claude for Finn #1", "ended"],
			["CX", "Codex for Finn", ""],
			["CL", "Claude for Finn #2", "design"],
		]);
	});
});

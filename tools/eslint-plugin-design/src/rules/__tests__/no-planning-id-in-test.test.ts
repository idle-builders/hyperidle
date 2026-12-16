/** A test title or file name says the behavior; a plan label in it is flagged. */

import { RuleTester } from "eslint";
import { describe, it } from "vitest";
import { noPlanningIdInTest } from "../no-planning-id-in-test.js";
import { ruleTester } from "./setup.js";

RuleTester.describe = describe as unknown as typeof RuleTester.describe;
RuleTester.it = it as unknown as typeof RuleTester.it;

const FILE = "/repo/layers/x/src/__tests__/thing.test.ts";
const titled = (title: string) => ({
	filename: FILE,
	code: `test(${JSON.stringify(title)}, () => {});`,
});

ruleTester.run("no-planning-id-in-test", noPlanningIdInTest, {
	valid: [
		titled("a stopped run ends its session"),
		titled("supports a11y labels and oauth2 tokens"),
		titled("uploads to object storage via S3"),
		titled("A run that fails is retried"),
	],
	invalid: [
		...[
			"AG4 — parent path",
			"T-abc123 merges",
			"honours the new key (S1)",
			"case 3 — nested blocks move",
			"case 1b: second child",
			"A: account scope pauses the agent",
		].map((title) => ({ ...titled(title), errors: [{ messageId: "title" as const }] })),
		{
			filename: "/repo/layers/x/src/__tests__/AM5-T8-block-anchor.test.ts",
			code: `test("anchors", () => {});`,
			errors: [{ messageId: "filename" as const }],
		},
	],
});

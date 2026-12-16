/**
 * design/no-planning-id-in-test
 *
 * A test file name or a `describe`/`test`/`it` title must say the behavior, not
 * cite the plan that asked for it (.claude/rules/testing.md § Structure: "No
 * planning labels (track letters, work-item ids)"). A track/work-item id
 * (`AG4`, `AM5-T8`, `BA9b`, a task id `T-abc123`) points at a document that
 * moves or disappears; the behavior it names does not.
 *
 * A bare id is matched only at the START of a filename or title ("AG4 — …"), so prose with a
 * letter+digit pair ("a11y", "oauth2") is not flagged. Labels that read as plan references wherever
 * they sit are matched anywhere in a title: an id in parentheses ("… (S1)"), a "case 3 —" prefix,
 * or a single-letter scenario prefix ("A: …").
 */

import { basename } from "node:path";
import type { Rule } from "eslint";
import { createRule } from "../util.js";

const TEST_SUFFIX = /\.(test|spec)\.tsx?$/;

// One or two uppercase letters + 1-3 digits + optional lowercase suffix letter,
// optionally followed by a second `-<letter?><digits>` segment (AM5-T8) — or a
// task id (T-<6 lowercase alnum>).
const PLANNING_ID = /^(?:[A-Z]{1,2}\d{1,3}[a-z]?(?:-[A-Z]?\d+[a-z]?)?|T-[0-9a-z]{6})\b/;

const PLANNING_LABEL_IN_TITLE =
	/\((?:[A-Z]{1,2}\d{1,3}[a-z]?|T-[0-9a-z]{6})\)|^case \d+[a-z]?\b|^[A-Z]: /;

function startsWithPlanningId(text: string): boolean {
	return PLANNING_ID.test(text);
}

function titleHasPlanningLabel(text: string): boolean {
	return startsWithPlanningId(text) || PLANNING_LABEL_IN_TITLE.test(text);
}

export const noPlanningIdInTest: Rule.RuleModule = createRule({
	meta: {
		type: "problem",
		docs: {
			description:
				"Forbid a track/work-item id or plan label in a test file name or describe/test/it title.",
		},
		schema: [],
		messages: {
			filename:
				"Test file name '{{name}}' starts with a planning id. Name the file after the behavior it tests, not the workpackage that asked for it.",
			title:
				"Title '{{title}}' carries a planning label. Say the behavior — planning labels belong in idle tasks, not test names (testing.md § Structure).",
		},
	},
	create(context) {
		const filename = context.filename;
		const base = basename(filename).replace(TEST_SUFFIX, "");
		return {
			Program(node) {
				if (startsWithPlanningId(base)) {
					context.report({ node, messageId: "filename", data: { name: basename(filename) } });
				}
			},
			CallExpression(node) {
				const callee = node.callee;
				if (callee.type !== "Identifier") return;
				if (!["describe", "test", "it"].includes(callee.name)) return;
				const first = node.arguments[0];
				if (first?.type !== "Literal" || typeof first.value !== "string") return;
				if (titleHasPlanningLabel(first.value)) {
					context.report({ node: first, messageId: "title", data: { title: first.value } });
				}
			},
		};
	},
});

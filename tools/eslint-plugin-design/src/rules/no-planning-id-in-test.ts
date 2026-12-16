/**
 * design/no-planning-id-in-test
 *
 * Test names describe behavior so readers can understand failures without the plan.
 */

import { basename } from "node:path";
import type { Rule } from "eslint";
import { createRule } from "../util.js";

const TEST_SUFFIX = /\.(test|spec)\.tsx?$/;

// One or two uppercase letters + 1-3 digits + optional lowercase suffix letter,
// optionally followed by a second `-<letter?><digits>` segment (AM5-T8) — or a
// task id (T-<6 lowercase alnum>).
const PLANNING_ID = /(?:[A-Z]{1,2}\d{1,3}[a-z]?(?:-[A-Z]?\d+[a-z]?)?|T-[0-9a-z]{6})/;
const LEADING_ID = new RegExp(String.raw`^(${PLANNING_ID.source})\b`);
const PARENTHESIZED_ID = new RegExp(String.raw`\((?!S3\))${PLANNING_ID.source}\)`);
const SCENARIO_PREFIX = /^(?:[A-Z]:\s|case \d+[a-z]?(?:\s*:\s|\s+[–—-]\s))/;

function startsWithPlanningId(text: string): boolean {
	const id = LEADING_ID.exec(text)?.[1];
	// S3 is the object storage protocol in test titles.
	return id !== undefined && id !== "S3";
}

function titleHasPlanningLabel(text: string): boolean {
	return startsWithPlanningId(text) || PARENTHESIZED_ID.test(text) || SCENARIO_PREFIX.test(text);
}

function isTestDeclaration(
	callee: Extract<Rule.Node, { type: "CallExpression" }>["callee"],
): boolean {
	if (callee.type === "Identifier") return ["describe", "test", "it"].includes(callee.name);
	const member = callee.type === "CallExpression" ? callee.callee : callee;
	if (
		member.type !== "MemberExpression" ||
		member.computed ||
		member.property.type !== "Identifier" ||
		member.object.type === "Super"
	) {
		return false;
	}
	const methods =
		callee.type === "CallExpression" ? ["each", "for"] : ["only", "skip", "todo", "concurrent"];
	return methods.includes(member.property.name) && isTestDeclaration(member.object);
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
				if (!isTestDeclaration(node.callee)) return;
				const first = node.arguments[0];
				if (!first) return;
				const title =
					first.type === "Literal"
						? first.value
						: first.type === "TemplateLiteral" && first.expressions.length === 0
							? first.quasis[0]?.value.cooked
							: undefined;
				if (typeof title === "string" && titleHasPlanningLabel(title)) {
					context.report({ node: first, messageId: "title", data: { title } });
				}
			},
		};
	},
});

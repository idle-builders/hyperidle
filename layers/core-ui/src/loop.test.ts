import { describe, expect, test } from "vitest";
import { toClose } from "./Loop";

const base = {
	id: "id-1",
	what: "It passes",
	by: "check" as const,
	state: "open" as const,
};

describe("done-when evidence", () => {
	test.each([
		[
			"a full UUID",
			"Created doc 39faec7d-0251-4f7a-b1c2-9876543210ab and linked it",
			"Created doc and linked it",
		],
		["two UUID groups", "Created doc 39faec7d-0251-... (team Acme)", "Created doc (team Acme)"],
		["one UUID group", "Review card d08244c7-...", "Review card"],
		[
			"a partial group and Unicode ellipsis",
			"Review card D08244C7-025… is ready.",
			"Review card is ready.",
		],
		[
			"multiple IDs and punctuation",
			"Linked doc (39faec7d-0251-...) to review D08244C7-....",
			"Linked doc to review.",
		],
		["only an ID", "  39faec7d-0251-4f7a-b1c2-9876543210ab  ", ""],
		[
			"a longer token",
			"Build x39faec7d-0251-4f7a-b1c2-9876543210ab is green.",
			"Build x39faec7d-0251-4f7a-b1c2-9876543210ab is green.",
		],
		["ordinary evidence", "The tests pass.  CI is green.", "The tests pass.  CI is green."],
		["missing evidence", null, ""],
	])("formats %s for display", (_label, how, expected) => {
		expect(toClose({ ...base, how }).how).toBe(expected);
	});
});

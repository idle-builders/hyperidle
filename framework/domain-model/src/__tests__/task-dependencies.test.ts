import { expect, test } from "vitest";
import { parseTaskDependencies } from "../actions/task.js";

test.each([
	{ raw: null, ids: [] },
	{ raw: undefined, ids: [] },
	{ raw: "", ids: [] },
	{ raw: "[]", ids: [] },
	{ raw: '["b",5,"a",null,"b"]', ids: ["b", "a", "b"] },
])("decodes stored dependencies $raw", ({ raw, ids }) => {
	expect(parseTaskDependencies(raw)).toEqual({ ok: true, ids });
});

test("distinguishes wrong shape from broken JSON for watcher diagnostics", () => {
	expect(parseTaskDependencies("{}")).toEqual({ ok: false, reason: "not_array" });
	expect(parseTaskDependencies("[")).toEqual({
		ok: false,
		reason: "invalid_json",
		error: expect.any(SyntaxError),
	});
});

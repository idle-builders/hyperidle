import { describe, expect, test } from "vitest";

import { findNavSection, navItemUrl } from "../lib/docs-nav.js";

describe("navItemUrl", () => {
	test("derives the docs URL from an entry id", () => {
		expect(navItemUrl("guides/user/getting-started", "/")).toBe(
			"/docs/guides/user/getting-started/",
		);
	});

	test("honours a subpath base", () => {
		expect(navItemUrl("deployment/laptop", "/hyperidle/")).toBe(
			"/hyperidle/docs/deployment/laptop/",
		);
	});
});

describe("findNavSection", () => {
	test("finds the section an entry id belongs to", () => {
		expect(findNavSection("deployment/laptop")?.id).toBe("installation");
		expect(findNavSection("guides/user/agents")?.id).toBe("user-guide");
		expect(findNavSection("product")?.id).toBe("concepts");
	});

	test("returns undefined for ids outside the nav", () => {
		expect(findNavSection("nope/nothing")).toBeUndefined();
	});
});

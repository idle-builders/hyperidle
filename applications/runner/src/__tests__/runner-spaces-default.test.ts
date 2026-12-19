/**
 * Runner spaces-dir default: dev/test modes redirect to dataDir; production
 * leaves HYPERIDLE_SPACES_DIR unset so agent-space falls back to ~/.hyperidle/spaces.
 */
import * as path from "node:path";
import { describe, expect, test } from "vitest";
import { runnerSpacesDirDefault } from "../runner-spaces-default.js";

const DATA = "/data/runner";

describe("runnerSpacesDirDefault", () => {
	test.each([
		["development", path.join(DATA, "spaces")],
		["dev", path.join(DATA, "spaces")],
		["test", path.join(DATA, "spaces")],
	])("mode %s → dataDir/spaces", (mode, expected) => {
		expect(runnerSpacesDirDefault(mode, DATA)).toBe(expected);
	});

	test.each([[undefined], ["production"], ["staging"]])(
		"mode %s → undefined (production default ~/.hyperidle/spaces unchanged)",
		(mode) => {
			expect(runnerSpacesDirDefault(mode, DATA)).toBeUndefined();
		},
	);
});

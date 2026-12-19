/**
 * spacesRoot() production default: ~/.hyperidle/spaces when HYPERIDLE_SPACES_DIR is
 * unset; set the env var to override (dev/test isolation).
 */
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { spacesRoot } from "../agent-space.js";

describe("spacesRoot", () => {
	let saved: string | undefined;

	beforeEach(() => {
		saved = process.env.HYPERIDLE_SPACES_DIR;
		delete process.env.HYPERIDLE_SPACES_DIR;
	});

	afterEach(() => {
		if (saved === undefined) {
			delete process.env.HYPERIDLE_SPACES_DIR;
		} else {
			process.env.HYPERIDLE_SPACES_DIR = saved;
		}
	});

	test("defaults to the hidden ~/.hyperidle/spaces when env var is unset (production default)", () => {
		expect(spacesRoot()).toBe(path.join(os.homedir(), ".hyperidle", "spaces"));
	});

	test("returns HYPERIDLE_SPACES_DIR when set (dev/test override)", () => {
		process.env.HYPERIDLE_SPACES_DIR = "/tmp/test-spaces";
		expect(spacesRoot()).toBe("/tmp/test-spaces");
	});
});

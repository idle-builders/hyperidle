/**
 * spacesRoot() production default: ~/.hyperidle/spaces when HYPERIDLE_SPACES_DIR is
 * unset; set the env var to override (dev/test isolation).
 */
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { deriveWorkingFolder, runSpacePath, spacesRoot } from "../agent-space.js";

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

test.each(["Codex for Pat", "Claude for Pat"])("%s uses the owner's existing run space", (name) => {
	expect(runSpacePath(name)).toBe(path.join(spacesRoot(), "Claude-for-Pat"));
});

describe("deriveWorkingFolder", () => {
	test("fresh runs in one thread work in separate folders inside the owner's space", () => {
		const folders = ["run-one", "run-two"].map((conversationRunId) =>
			deriveWorkingFolder("/space", { callingThreadId: "thread-42", conversationRunId }),
		);
		expect(folders).toEqual([
			path.join("/space", "conversations", "thread-42", "run-one"),
			path.join("/space", "conversations", "thread-42", "run-two"),
		]);
	});
	test("resume path wins over all other params", () => {
		const result = deriveWorkingFolder("/space", {
			resumeSandboxPath: "/old/path",
			taskId: "task-1",
			callingThreadId: "thread-1",
		});
		expect(result).toBe("/old/path");
	});

	test("taskId → tasks/<id>", () => {
		const result = deriveWorkingFolder("/space", { taskId: "t-abc" });
		expect(result).toBe("/space/tasks/t-abc");
	});

	test("callingThreadId → conversations/<id>", () => {
		const result = deriveWorkingFolder("/space", { callingThreadId: "thread-42" });
		expect(result).toBe("/space/conversations/thread-42");
	});

	test("throws when no routing key is supplied", () => {
		expect(() => deriveWorkingFolder("/space", {})).toThrow("deriveWorkingFolder");
	});

	test("taskId takes priority over callingThreadId", () => {
		const result = deriveWorkingFolder("/space", {
			taskId: "t-123",
			callingThreadId: "thread-999",
		});
		expect(result).toBe("/space/tasks/t-123");
	});

	test.each([
		{ label: "empty taskId", params: { taskId: "" } },
		{ label: "taskId with forward slash", params: { taskId: "task/bad" } },
		{ label: "taskId with backslash", params: { taskId: "task\\bad" } },
		{ label: "taskId is dot", params: { taskId: "." } },
		{ label: "taskId is dot-dot", params: { taskId: ".." } },
		{ label: "empty callingThreadId", params: { callingThreadId: "" } },
		{ label: "callingThreadId with slash", params: { callingThreadId: "thread/bad" } },
		{ label: "callingThreadId is dot", params: { callingThreadId: "." } },
	])("$label throws", ({ params }) => {
		expect(() => deriveWorkingFolder("/space", params)).toThrow("deriveWorkingFolder");
	});
});

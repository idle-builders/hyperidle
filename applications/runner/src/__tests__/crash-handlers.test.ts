import type { Logger } from "@hyperidle/diagnostics";
import { afterEach, describe, expect, it, vi } from "vitest";
import { makeUncaughtExceptionHandler, makeUnhandledRejectionHandler } from "../crash-handlers.js";

function makeTestLogger(): Logger {
	return {
		debug: vi.fn(),
		info: vi.fn(),
		warn: vi.fn(),
		error: vi.fn(),
	};
}

function mockFatalExit() {
	vi.spyOn(process.stderr, "write").mockImplementation((_chunk, _encoding, callback) => {
		callback?.();
		return true;
	});
	return vi.spyOn(process, "exit").mockImplementation(() => {
		throw new Error("process.exit called");
	});
}

afterEach(() => vi.restoreAllMocks());

describe("makeUnhandledRejectionHandler", () => {
	it.each([
		{ reason: new Error("promise rejected"), expected: "Error: promise rejected" },
		{ reason: "string reason", expected: "string reason" },
		{ reason: Object.create(null) as object, expected: "null prototype" },
	])("logs $expected before exiting with failure", ({ reason, expected }) => {
		const logger = makeTestLogger();
		const exit = mockFatalExit();
		const handler = makeUnhandledRejectionHandler(logger);

		expect(() => handler(reason)).toThrow("process.exit called");
		expect(logger.error).toHaveBeenCalledExactlyOnceWith("unhandled rejection", {
			reason: expect.stringContaining(expected),
		});
		expect(logger.error).toHaveBeenCalledBefore(exit);
		expect(exit).toHaveBeenCalledExactlyOnceWith(1);
	});
});

describe("makeUncaughtExceptionHandler", () => {
	it("logs the exception and stack before exiting with failure", () => {
		const logger = makeTestLogger();
		const exit = mockFatalExit();
		const handler = makeUncaughtExceptionHandler(logger);

		expect(() => handler(new Error("bad things happened"))).toThrow("process.exit called");
		expect(logger.error).toHaveBeenCalledExactlyOnceWith("uncaught exception", {
			error: "bad things happened",
			stack: expect.stringContaining("Error: bad things happened"),
		});
		expect(logger.error).toHaveBeenCalledBefore(exit);
		expect(exit).toHaveBeenCalledExactlyOnceWith(1);
	});
});

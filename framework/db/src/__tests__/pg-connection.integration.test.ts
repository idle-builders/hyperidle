import { describe, expect, it } from "vitest";
import { DEFAULT_PG_POOL_SIZE, parsePgPoolSize } from "../connection.js";

describe("PostgreSQL pool-size parsing", () => {
	it("parsePgPoolSize returns default when undefined", () => {
		expect(parsePgPoolSize(undefined)).toBe(DEFAULT_PG_POOL_SIZE);
	});

	it("parsePgPoolSize accepts numeric strings (env-var path)", () => {
		expect(parsePgPoolSize("15")).toBe(15);
	});

	it("parsePgPoolSize returns override when positive integer", () => {
		expect(parsePgPoolSize(25)).toBe(25);
	});

	it("parsePgPoolSize rejects non-positive and non-integer", () => {
		expect(() => parsePgPoolSize(0)).toThrow();
		expect(() => parsePgPoolSize(-5)).toThrow();
		expect(() => parsePgPoolSize(1.5)).toThrow();
		expect(() => parsePgPoolSize("nope")).toThrow();
	});
});

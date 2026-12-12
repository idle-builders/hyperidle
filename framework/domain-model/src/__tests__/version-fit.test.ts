import { describe, expect, it } from "vitest";
import { versionFits } from "../version-fit.js";

describe("versionFits", () => {
	it("fits when major.minor match and patch differs", () => {
		expect(versionFits("1.0.3", "1.0.5")).toBe(true);
	});

	it("does not fit when minor differs", () => {
		expect(versionFits("1.0.3", "1.1.0")).toBe(false);
	});

	it("does not fit when major differs", () => {
		expect(versionFits("1.0.0", "2.0.0")).toBe(false);
	});

	it("fits when both are pre-release on same major.minor", () => {
		expect(versionFits("1.0.0-rc.7", "1.0.1")).toBe(true);
	});

	it("returns true when client version is unknown (fail-open)", () => {
		expect(versionFits("unknown", "1.0.0")).toBe(true);
	});

	it("returns true when server version is unknown (fail-open)", () => {
		expect(versionFits("1.0.0", "unknown")).toBe(true);
	});

	it("returns true for empty string versions (fail-open)", () => {
		expect(versionFits("", "1.0.0")).toBe(true);
	});
});

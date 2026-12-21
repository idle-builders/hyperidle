import { describe, expect, it } from "vitest";
import { versionFits } from "../version-fit.js";

describe("versionFits", () => {
	it.each([
		// same major → compatible
		["1.0.0", "1.0.0", true],
		["1.0.0-rc.7", "1.0.0-rc.7", true],
		["1.0.3", "1.0.5", true],
		["1.0.3", "1.1.0", true],
		["1.0.0-rc.6", "1.0.0-rc.7", true],
		["1.0.0-rc.7", "1.0.0", true],
		// different major → incompatible
		["1.0.0", "2.0.0", false],
		["1.x", "2.x", false],
		["1.0.0", "10.0.0", false],
		// empty or unknown → fail open (compatible)
		["unknown", "1.0.0", true],
		["1.0.0", "unknown", true],
		["", "1.0.0", true],
		["1.0.0", "", true],
		["", "", true],
	])("versionFits(%j, %j) is %j", (client, server, fits) => {
		expect(versionFits(client, server)).toBe(fits);
	});
});

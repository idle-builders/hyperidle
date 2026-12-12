import { describe, expect, it } from "vitest";
import { versionFits } from "../version-fit.js";

describe("versionFits", () => {
	it.each([
		["1.0.0", "1.0.0", true],
		["1.0.0-rc.7", "1.0.0-rc.7", true],
		["1.0.3", "1.0.5", false],
		["1.0.3", "1.1.0", false],
		["1.0.0", "2.0.0", false],
		["1.0.0-rc.6", "1.0.0-rc.7", false],
		["1.0.0-rc.7", "1.0.0", false],
		["unknown", "1.0.0", false],
		["", "1.0.0", true],
		["1.0.0", "", true],
		["", "", true],
	])("versionFits(%j, %j) is %j", (client, server, fits) => {
		expect(versionFits(client, server)).toBe(fits);
	});
});

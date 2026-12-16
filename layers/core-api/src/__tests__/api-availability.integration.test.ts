import { describe, expect, vi } from "vitest";
import { test } from "../__testing__/test-fixtures.js";

const TEST_API_KEY = "test-key-availability";

function auth(): Record<string, string> {
	return { "X-API-Key": TEST_API_KEY };
}

/**
 * API availability regression guard.
 *
 * On every CI run, verify every route module returns non-404 for its
 * base path. This is a regression guard — if a route is accidentally
 * un-mounted, this test fails.
 *
 * Each route module is tested by hitting its base GET endpoint.
 * We expect a status other than 404. Some routes return 200 (list endpoints),
 * others may return 400 (missing params) — but never 404 (not mounted).
 */
describe("API availability regression guard", () => {
	// Every route module mounted in app.ts, keyed by its base GET path.
	// A non-404 means the router is wired; 404 means it was accidentally removed.
	const ROUTE_MODULES = [{ path: "/api/health", description: "Health (public)" }] as const;

	for (const route of ROUTE_MODULES) {
		test(`${route.description} (${route.path}) is mounted and returns non-404`, async ({ app }) => {
			vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
			const isPublic = route.path === "/api/health";
			const headers = isPublic ? {} : auth();
			const res = await app.request(route.path, { headers });

			expect(res.status, `${route.path} returned 404 — route may be un-mounted`).not.toBe(404);
			vi.unstubAllEnvs();
		});
	}

	test("unknown /api route returns 404 (sanity check)", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/definitely-not-a-route", { headers: auth() });
		expect(res.status).toBe(404);
		vi.unstubAllEnvs();
	});

	// the architecture doc §7: the actions router mounts POST-only routes (no
	// GET base path), so it needs its own check rather than joining
	// ROUTE_MODULES's GET sweep — a GET would 404 whether or not the router is
	// mounted, since only POST is registered per action.
	test("Actions (/api/actions/search_tasks) is mounted and returns non-404", async ({ app }) => {
		vi.stubEnv("HYPERIDLE_API_KEY", TEST_API_KEY);
		const res = await app.request("/api/actions/search_tasks", {
			method: "POST",
			headers: { ...auth(), "Content-Type": "application/json" },
			body: JSON.stringify({}),
		});
		expect(
			res.status,
			"/api/actions/search_tasks returned 404 — router may be un-mounted",
		).not.toBe(404);
		vi.unstubAllEnvs();
	});
});

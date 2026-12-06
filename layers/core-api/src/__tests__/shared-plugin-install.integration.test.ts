import { fileURLToPath } from "node:url";
import { teams, users } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { giveUserKey, newUserKey } from "@hyperidle/user";
import { bootCoreApi } from "../boot.js";
import { applyFactoryCoreState } from "../bootstrap/factory-state.js";
import { composeApiApplication } from "../compose-api-application.js";

const bundledPluginsDir = fileURLToPath(new URL("../../../../plugins", import.meta.url));

const folder = {
	kind: "folder",
	path: fileURLToPath(new URL("../../../../plugins/document-management", import.meta.url)),
};
const installed = { ok: true, data: { id: "document-management@team" } };

describe("plugin installs over HTTP", () => {
	const cases = [
		{
			label: "refuses a folder on a shared server",
			sharedServer: true,
			source: folder,
			status: 422,
			body: {
				ok: false,
				problems: [{ code: "install_failed", message: expect.stringMatching(/shared server/i) }],
			},
		},
		{
			label: "installs a bundled plugin on a shared server",
			sharedServer: true,
			source: { kind: "bundled", name: "document-management" },
			status: 200,
			body: installed,
		},
		{
			label: "installs the same folder on a local server",
			sharedServer: false,
			source: folder,
			status: 200,
			body: installed,
		},
	];
	for (const { label, sharedServer, source, status, body } of cases) {
		test(label, async ({ db }) => {
			await applyFactoryCoreState(db);
			const createdAt = new Date().toISOString();
			await db.insert(teams).values({ id: "team", name: "Team", createdAt });
			await db.insert(users).values({
				id: "founder",
				kind: "human",
				name: "Founder",
				role: "founder",
				status: "active",
				createdAt,
			});
			const key = newUserKey();
			await giveUserKey(db, "founder", key);

			const core = await bootCoreApi({ db, bundledPluginsDir, sharedServer });
			try {
				const app = composeApiApplication({
					middleware: core.middleware,
					preAuthRegistrars: [core.registerPreAuthRoutes],
					apps: [core.app],
				});
				const res = await app.request("/api/actions/edit_plugin", {
					method: "POST",
					headers: { "Content-Type": "application/json", "X-API-Key": key },
					body: JSON.stringify({ source: { ...source, scope: { kind: "team", teamId: "team" } } }),
				});

				expect(res.status).toBe(status);
				expect(await res.json()).toMatchObject(body);
			} finally {
				core.disposeWebSocket();
				for (const dispose of core.disposers) dispose();
			}
		});
	}
});

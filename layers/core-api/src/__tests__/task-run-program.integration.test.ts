/**
 * startRun writes the caller-supplied program onto the run user row and
 * uses it to form the display name: "Claude for …" vs "Codex for …".
 */

import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import { and, eq } from "drizzle-orm";
import { describe, expect } from "vitest";
import { type IntegrationFixtures, test } from "../__testing__/test-fixtures.js";

const FOUNDER_ID = "u-rp-founder";
const NOW = new Date().toISOString();

async function setup(
	db: HyperIdleDb,
	teamId: string,
	asPerson: IntegrationFixtures["asPerson"],
): Promise<void> {
	await db.insert(teams).values({ id: teamId, name: teamId, createdAt: NOW });
	await db
		.insert(users)
		.values([
			{
				id: FOUNDER_ID,
				kind: "human",
				name: "Founder",
				role: "founder",
				status: "active",
				createdAt: NOW,
			},
			{
				id: "system:propagation",
				name: "Propagation System",
				role: "system",
				status: "active",
				createdAt: NOW,
			},
		])
		.onConflictDoNothing();
	await db.insert(userTeams).values({ userId: FOUNDER_ID, teamId });
	await asPerson(FOUNDER_ID);
}

describe("startRun — program stored and name formed from program", () => {
	test("default program is claude and name is 'Claude for Founder'", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "rp-team-default";
		await setup(db, teamId, asPerson);

		const res = await app.request("/api/actions/edit_task", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ teamId, title: "default-program task", startRun: true }),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as { ok: boolean };
		expect(body.ok).toBe(true);

		const runs = await db
			.select()
			.from(users)
			.where(and(eq(users.run, true), eq(users.kind, "ai")));
		expect(runs).toHaveLength(1);
		expect(runs[0]?.name).toBe("Claude for Founder");
		expect(runs[0]?.program).toBe("claude");
	});

	test("program codex makes name 'Codex for Founder' and stores program", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "rp-team-codex";
		await setup(db, teamId, asPerson);

		const res = await app.request("/api/actions/edit_task", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				teamId,
				title: "codex-program task",
				startRun: true,
				program: "codex",
			}),
		});
		expect(res.status).toBe(200);
		const body = (await res.json()) as { ok: boolean };
		expect(body.ok).toBe(true);

		const runs = await db
			.select()
			.from(users)
			.where(and(eq(users.run, true), eq(users.kind, "ai")));
		expect(runs).toHaveLength(1);
		expect(runs[0]?.name).toBe("Codex for Founder");
		expect(runs[0]?.program).toBe("codex");
	});
});

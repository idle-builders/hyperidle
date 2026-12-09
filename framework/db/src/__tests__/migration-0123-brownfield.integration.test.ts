/**
 * Brownfield migration test for 0123: retire role-personas agents and documents.
 *
 * Verifies that an existing role-personas install has its agents retired,
 * its agent_file documents archived, its contribution rows deleted, and
 * the plugin state set to removed.
 */

import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { PGlite } from "@electric-sql/pglite";
import { sql } from "drizzle-orm";
import { drizzle } from "drizzle-orm/pglite";
import { migrate } from "drizzle-orm/pglite/migrator";
import { afterAll, describe, expect, it } from "vitest";

const DIRNAME = fileURLToPath(new URL(".", import.meta.url));
const DRIZZLE_FOLDER = resolve(DIRNAME, "../../drizzle");
const NOW = "2026-01-01T00:00:00.000Z";

function migrationsUpTo(idx: number): string {
	const tmpDir = mkdtempSync(join(tmpdir(), "drizzle-brownfield-0123-"));
	cpSync(DRIZZLE_FOLDER, tmpDir, { recursive: true });
	const journal = JSON.parse(readFileSync(join(DRIZZLE_FOLDER, "meta/_journal.json"), "utf-8")) as {
		entries: Array<{ idx: number }>;
	};
	journal.entries = journal.entries.filter((e) => e.idx <= idx);
	writeFileSync(join(tmpDir, "meta/_journal.json"), JSON.stringify(journal, null, 2));
	return tmpDir;
}

describe("migration 0123: retire role-personas agents and documents — brownfield", () => {
	const clients: PGlite[] = [];
	const tempDirs: string[] = [];
	afterAll(async () => {
		await Promise.allSettled(clients.map((c) => c.close()));
		for (const d of tempDirs) rmSync(d, { recursive: true, force: true });
	});

	it("retires agents, archives documents, deletes contributions, marks plugin removed", async () => {
		const client = new PGlite();
		clients.push(client);
		await client.waitReady;
		const db = drizzle(client);
		const before = migrationsUpTo(122);
		tempDirs.push(before);
		await migrate(db, { migrationsFolder: before });

		// Seed: system user, a founder, and a team.
		await db.execute(sql`
			INSERT INTO users (id, kind, name, role, status, created_at)
			VALUES
				('system:propagation', 'ai', 'system', 'system', 'active', ${NOW}),
				('u-finn', 'human', 'Finn', 'founder', 'active', ${NOW}),
				('pa_builder000000000000', 'ai', 'Builder', 'agent', 'active', ${NOW}),
				('pa_designer00000000000', 'ai', 'Designer', 'agent', 'active', ${NOW})`);
		await db.execute(sql`
			INSERT INTO teams (id, name, is_global, created_at)
			VALUES ('team-a', 'Team A', FALSE, ${NOW})`);
		await db.execute(sql`
			INSERT INTO user_teams (user_id, team_id)
			VALUES ('u-finn', 'team-a'), ('pa_builder000000000000', 'team-a'), ('pa_designer00000000000', 'team-a')`);

		// Seed: an enabled role-personas plugin install.
		await db.execute(sql`
			INSERT INTO plugins (id, name, version, state, scope_kind, scope_team_id, source_kind, source_address, installed_at, updated_at)
			VALUES ('role-personas@team-a', 'role-personas', '1.0.0', 'enabled', 'team', 'team-a', 'bundled', 'role-personas', ${NOW}, ${NOW})`);

		// Seed: contributed agents.
		await db.execute(sql`
			INSERT INTO plugin_contributions (id, plugin_id, kind, entity_id, created_at)
			VALUES
				('pc-builder', 'role-personas@team-a', 'agent', 'pa_builder000000000000', ${NOW}),
				('pc-designer', 'role-personas@team-a', 'agent', 'pa_designer00000000000', ${NOW})`);

		await db.execute(sql`
			INSERT INTO documents (id, scope_kind, scope_id, title, body, format, status, slot, parent_kind, parent_id, updated_by, created_at, updated_at)
			VALUES ('doc-builder-identity', 'user', 'pa_builder000000000000', 'Builder identity', 'Build things.', 'markdown', 'active', 'agent_file', 'agent', 'pa_builder000000000000', 'u-finn', ${NOW}, ${NOW})`);
		await db.execute(sql`
			INSERT INTO plugin_contributions (id, plugin_id, kind, entity_id, created_at)
			VALUES ('pc-doc-builder', 'role-personas@team-a', 'document', 'doc-builder-identity', ${NOW})`);

		await db.execute(sql`
			INSERT INTO threads (id, host_kind, host_id, initiator_id, participants, last_active_at, created_at)
			VALUES ('history', 'team', 'team-a', 'u-finn', '["u-finn","pa_builder000000000000"]', ${NOW}, ${NOW})`);
		await db.execute(sql`
			INSERT INTO messages (id, sender_id, thread_id, type, payload, client_key, created_at)
			VALUES ('old-reply', 'pa_builder000000000000', 'history', 'plain', '{"text":"Already built."}', 'old-reply', ${NOW})`);

		// Seed: an unrelated active agent and document that must not be touched.
		await db.execute(sql`
			INSERT INTO users (id, kind, name, role, status, created_at)
			VALUES ('pa_unrelated0000000000', 'ai', 'Unrelated', 'agent', 'active', ${NOW})`);
		await db.execute(sql`
			INSERT INTO documents (id, scope_kind, scope_id, title, body, format, status, slot, updated_by, created_at, updated_at)
			VALUES ('doc-unrelated', 'team', 'team-a', 'Unrelated', 'Untouched.', 'markdown', 'active', 'ordinary', 'u-finn', ${NOW}, ${NOW})`);

		const after = migrationsUpTo(123);
		tempDirs.push(after);
		await migrate(db, { migrationsFolder: after });

		// Plugin is removed.
		const pluginRows = (await db.execute(
			sql`SELECT id, state FROM plugins WHERE name = 'role-personas'`,
		)) as { rows: Array<{ id: string; state: string }> };
		expect(pluginRows.rows).toHaveLength(1);
		expect(pluginRows.rows[0]?.state).toBe("removed");

		// Contributed agents are retired.
		const agentRows = (await db.execute(
			sql`SELECT id, status FROM users WHERE id IN ('pa_builder000000000000', 'pa_designer00000000000')`,
		)) as { rows: Array<{ id: string; status: string }> };
		expect(agentRows.rows).toEqual(
			expect.arrayContaining([
				{ id: "pa_builder000000000000", status: "retired" },
				{ id: "pa_designer00000000000", status: "retired" },
			]),
		);
		const history = await db.execute(
			sql`SELECT sender_id, payload FROM messages WHERE id = 'old-reply'`,
		);
		expect(history.rows).toEqual([
			{ sender_id: "pa_builder000000000000", payload: '{"text":"Already built."}' },
		]);

		// Contributed document is archived.
		const docRows = (await db.execute(
			sql`SELECT id, status FROM documents WHERE id = 'doc-builder-identity'`,
		)) as { rows: Array<{ id: string; status: string }> };
		expect(docRows.rows[0]?.status).toBe("archived");

		// Contribution rows are deleted.
		const contributions = (await db.execute(
			sql`SELECT id FROM plugin_contributions WHERE plugin_id = 'role-personas@team-a'`,
		)) as { rows: Array<{ id: string }> };
		expect(contributions.rows).toHaveLength(0);

		// Unrelated agent and document are untouched.
		const unrelatedAgent = (await db.execute(
			sql`SELECT status FROM users WHERE id = 'pa_unrelated0000000000'`,
		)) as { rows: Array<{ status: string }> };
		expect(unrelatedAgent.rows[0]?.status).toBe("active");

		const unrelatedDoc = (await db.execute(
			sql`SELECT status FROM documents WHERE id = 'doc-unrelated'`,
		)) as { rows: Array<{ status: string }> };
		expect(unrelatedDoc.rows[0]?.status).toBe("active");
	});
});

/**
 * Installing the document-management plugin materializes the librarian agent
 * (users row) and three workflow rows. A second install for the same team
 * is idempotent. Two teams installing independently each compute their own
 * deterministic id from `scopeKind`/`scopeId` in the hash, so each team's
 * install is its own `plugins` row and its own skill documents, and neither
 * overwrites the other (`not_found` under the visibility rule, if it tried).
 *
 * Uses the real DB + app fixture. Each test is self-contained.
 */

import { cpSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
	documents,
	type HyperIdleDb,
	teams,
	users,
	userTeams,
	workflowSteps,
	workflows,
} from "@hyperidle/db";
import type { DocumentRow } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import { agentItemId, skillItemId, workflowItemId } from "@hyperidle/settings";
import { findUser } from "@hyperidle/user";
import { and, eq, inArray } from "drizzle-orm";
import type { Hono } from "hono";
import { afterEach, describe, expect } from "vitest";
import { test } from "../../__testing__/test-fixtures.js";
import type { ActionContext } from "../../actions/action.js";
import { buildCoreActions } from "../../actions/compose.js";

const API_KEY = "test-km-plugin";
const PLUGIN_ROOT = resolve("plugins/document-management");
const PLUGIN_ID = "document-management";
const T = "t-test";
const INSTALLED_ID = `${PLUGIN_ID}@${T}`;
const SKILL_DIR = "post-task-retro";

interface ActionEnvelope<T> {
	readonly ok: boolean;
	readonly data?: T;
	readonly problems?: ReadonlyArray<{ readonly code: string; readonly message: string }>;
}

function auth(): Record<string, string> {
	return { "X-API-Key": API_KEY };
}

async function callActionAs<T>(
	name: string,
	body: Record<string, unknown>,
	actorId: string,
	db: HyperIdleDb,
	eventBus: EventBus,
): Promise<ActionEnvelope<T>> {
	const actions = buildCoreActions({});
	const action = actions.find((a) => a.declaration.name === name);
	if (!action) throw new Error(`action not found: ${name}`);
	const ctx: ActionContext = { actor: actorId, db, eventBus, now: new Date().toISOString() };
	const result = await action.run(ctx, body);
	return result.ok
		? { ok: true, data: result.data as T }
		: {
				ok: false,
				problems: (
					result as { ok: false; problems: ReadonlyArray<{ code: string; message: string }> }
				).problems,
			};
}

const tempDirs: string[] = [];

afterEach(() => {
	for (const dir of tempDirs) {
		try {
			rmSync(dir, { recursive: true, force: true });
		} catch {}
	}
	tempDirs.length = 0;
});

function copyPluginToTemp(): string {
	const dir = join(tmpdir(), `km-plugin-test-${Date.now()}-${Math.random().toString(36).slice(2)}`);
	mkdirSync(dir, { recursive: true });
	cpSync(PLUGIN_ROOT, dir, { recursive: true });
	tempDirs.push(dir);
	return dir;
}

/** The install route writes documents through `edit_document`, which needs a
 * real actor for the `changes` row it appends — the auth middleware's
 * API-key fallback resolves to this id when no human is seeded.
 * `onConflictDoNothing` so a second install in the same test is safe. */
async function seedFounder(db: HyperIdleDb): Promise<void> {
	await db
		.insert(teams)
		.values({ id: T, name: "Test Team", createdAt: "2026-01-01T00:00:00Z" })
		.onConflictDoNothing();
	await db
		.insert(users)
		.values({
			id: "u-founder",
			kind: "human",
			name: "Founder",
			role: "founder",
			status: "active",
			createdAt: "2026-01-01T00:00:00Z",
		})
		.onConflictDoNothing();
}

async function editPlugin(app: Hono, body: unknown): Promise<Response> {
	return app.request("/api/actions/edit_plugin", {
		method: "POST",
		headers: { ...auth(), "Content-Type": "application/json" },
		body: JSON.stringify(body),
	});
}

async function installKmPlugin(
	db: HyperIdleDb,
	app: Hono,
	asPerson: () => Promise<void>,
): Promise<Response> {
	await seedFounder(db);
	await asPerson();
	const pluginDir = copyPluginToTemp();
	return editPlugin(app, {
		source: { kind: "folder", path: pluginDir, scope: { kind: "team", teamId: T } },
	});
}

async function installKmPluginForTeam(
	db: HyperIdleDb,
	app: Hono,
	teamId: string,
	asPerson: () => Promise<void>,
): Promise<Response> {
	await seedFounder(db);
	await asPerson();
	const pluginDir = copyPluginToTemp();
	return editPlugin(app, {
		source: { kind: "folder", path: pluginDir, scope: { kind: "team", teamId } },
	});
}

describe("document-management plugin install", () => {
	test("materializes the librarian agent, its three workflows, and the retro prompt's guards — reinstall restores an unedited trigger", async ({
		db,
		app,
		asPerson,
	}) => {
		const res = await installKmPlugin(db, app, () => asPerson("u-founder"));
		expect(res.status).toBe(200);
		const body = await res.json();
		expect(body.data.id).toBe(INSTALLED_ID);

		const agentId = agentItemId(PLUGIN_ID, "librarian", "team", T);
		const agent = await findUser(db, { id: agentId });
		expect(agent?.name).toBe("Document Librarian");
		expect(agent?.kind).toBe("ai");
		expect(agent?.teamIds).toEqual([T]);
		expect(agent?.status).toBe("active");

		const decayId = workflowItemId(PLUGIN_ID, "document-decay", "team", T);
		const promotionId = workflowItemId(PLUGIN_ID, "document-triage", "team", T);
		const retroId = workflowItemId(PLUGIN_ID, "post-task-retro", "team", T);
		const [decay] = await db.select().from(workflowSteps).where(eq(workflowSteps.id, decayId));
		const [promotion] = await db
			.select()
			.from(workflowSteps)
			.where(eq(workflowSteps.id, promotionId));
		const [retro] = await db.select().from(workflowSteps).where(eq(workflowSteps.id, retroId));

		expect(decay?.schedule).toBe("0 3 * * 0");
		expect(promotion?.schedule).toBe("0 4 * * 0");
		expect(decay?.event).toBeNull();
		expect(promotion?.event).toBeNull();
		expect(retro?.event).toBe("task.changed");
		expect(retro?.schedule).toBeNull();

		const [promptDoc] = await db
			.select()
			.from(documents)
			.where(and(eq(documents.parentKind, "workflow"), eq(documents.parentId, retroId)));
		expect(promptDoc?.body).toContain("if the task is not a root task (it has a parent), stop");

		// An upgraded row that lost the plugin's trigger (an older install, no filter) gets it back
		// on reinstall, because nobody edited it.
		await db.update(workflowSteps).set({ filter: null }).where(eq(workflowSteps.id, retroId));
		const due = "2020-01-05T03:00:00.000Z";
		await db.update(workflowSteps).set({ nextRunAt: due }).where(eq(workflowSteps.id, decayId));

		// Second install (reinstall) — same rows, and the plugin's trigger again.
		await installKmPlugin(db, app, () => asPerson("u-founder"));
		const [retroAfter] = await db.select().from(workflowSteps).where(eq(workflowSteps.id, retroId));
		expect(retroAfter?.filter).toBe(JSON.stringify({ state: "done" }));
		const agentsAfter = await db.select().from(users).where(eq(users.id, agentId));
		const workflowsAfter = await db
			.select()
			.from(workflowSteps)
			.where(inArray(workflowSteps.id, [decayId, promotionId, retroId]));
		expect(agentsAfter).toHaveLength(1);
		expect(workflowsAfter).toHaveLength(3);
		expect(workflowsAfter.find((row) => row.id === decayId)?.nextRunAt).toBe(due);
	});

	test("refuses a source folder with no plugin.json", async ({ db, app, asPerson }) => {
		await seedFounder(db);
		await asPerson("u-founder");
		const emptyDir = join(
			tmpdir(),
			`empty-plugin-${Date.now()}-${Math.random().toString(36).slice(2)}`,
		);
		mkdirSync(emptyDir, { recursive: true });
		tempDirs.push(emptyDir);

		const res = await editPlugin(app, {
			source: { kind: "folder", path: emptyDir, scope: { kind: "team", teamId: T } },
		});

		expect(res.status).not.toBe(200);
	});
});

describe("document-management plugin — team-scope isolation", () => {
	test("two teams installing at team scope get independent agent, workflow, and skill-document rows", async ({
		db,
		app,
		eventBus,
		asPerson,
	}) => {
		await db.insert(teams).values([
			{ id: "team-alpha", name: "Alpha", createdAt: "2026-01-01T00:00:00.000Z" },
			{ id: "team-beta", name: "Beta", createdAt: "2026-01-01T00:00:00.000Z" },
		]);
		// A real team member per team.
		await db.insert(users).values([
			{
				id: "u-alpha-member",
				kind: "human",
				name: "Alpha Member",
				role: "member",
				status: "active",
				createdAt: "2026-01-01T00:00:00Z",
			},
			{
				id: "u-beta-member",
				kind: "human",
				name: "Beta Member",
				role: "member",
				status: "active",
				createdAt: "2026-01-01T00:00:00Z",
			},
		]);
		await db.insert(userTeams).values({ userId: "u-alpha-member", teamId: "team-alpha" });
		await db.insert(userTeams).values({ userId: "u-beta-member", teamId: "team-beta" });

		const resAlpha = await installKmPluginForTeam(db, app, "team-alpha", () =>
			asPerson("u-founder"),
		);
		expect(resAlpha.status).toBe(200);

		const skillIdAlpha = skillItemId(PLUGIN_ID, SKILL_DIR, "team", "team-alpha");
		// Team alpha edits its own copy's body before team beta installs.
		const editRes = await callActionAs(
			"edit_document",
			{ id: skillIdAlpha, body: "TEAM ALPHA EDITED CONTENT" },
			"u-alpha-member",
			db,
			eventBus,
		);
		expect(editRes.ok).toBe(true);

		const resBeta = await installKmPluginForTeam(db, app, "team-beta", () => asPerson("u-founder"));
		expect(resBeta.status).toBe(200);

		// Agent ids differ — different teams → different hash — and each is its
		// own row, bound to its own team.
		const idAlpha = agentItemId(PLUGIN_ID, "librarian", "team", "team-alpha");
		const idBeta = agentItemId(PLUGIN_ID, "librarian", "team", "team-beta");
		expect(idAlpha).not.toBe(idBeta);
		const agentAlpha = await findUser(db, { id: idAlpha });
		const agentBeta = await findUser(db, { id: idBeta });
		expect(agentAlpha?.teamIds).toEqual(["team-alpha"]);
		expect(agentBeta?.teamIds).toEqual(["team-beta"]);

		// Workflow ids differ and neither team's install superseded the
		// other's — both stay live.
		const decayIdAlpha = workflowItemId(PLUGIN_ID, "document-decay", "team", "team-alpha");
		const decayIdBeta = workflowItemId(PLUGIN_ID, "document-decay", "team", "team-beta");
		expect(decayIdAlpha).not.toBe(decayIdBeta);
		const decayRowsAlpha = await db.select().from(workflows).where(eq(workflows.id, decayIdAlpha));
		const decayRowsBeta = await db.select().from(workflows).where(eq(workflows.id, decayIdBeta));
		expect(decayRowsAlpha, "alpha keeps its own install").toHaveLength(1);
		expect(decayRowsBeta, "beta has its own install").toHaveLength(1);

		// Skill documents: no collision, no shared row — alpha's edit survives
		// beta's later install of the SAME plugin at its own team scope. A
		// person reads both teams' copies — every team's knowledge is everyone's.
		const skillIdBeta = skillItemId(PLUGIN_ID, SKILL_DIR, "team", "team-beta");
		expect(skillIdAlpha).not.toBe(skillIdBeta);
		const alphaRows = await db.select().from(documents).where(eq(documents.id, skillIdAlpha));
		expect(alphaRows[0]?.body).toBe("TEAM ALPHA EDITED CONTENT");
		const shippedBody = readFileSync(join(PLUGIN_ROOT, "skills", SKILL_DIR, "SKILL.md"), "utf-8");
		const betaRows = await db.select().from(documents).where(eq(documents.id, skillIdBeta));
		expect(betaRows[0]?.body).toBe(shippedBody);

		const alphaBody = await callActionAs<readonly DocumentRow[]>(
			"search_documents",
			{ ids: [skillIdAlpha, skillIdBeta] },
			"u-alpha-member",
			db,
			eventBus,
		);
		expect((alphaBody.data ?? []).map((d) => d.id).sort()).toEqual(
			[skillIdAlpha, skillIdBeta].sort(),
		);
	});
});

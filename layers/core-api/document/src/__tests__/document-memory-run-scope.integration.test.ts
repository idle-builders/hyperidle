/**
 * Memory scope for run rows:
 * - run with discipline → factory scope (portable across repos/teams)
 * - run without discipline → team scope (default place)
 * - named agent → user/self scope (private, unchanged)
 */
import { type HyperIdleDb, users, userTeams } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { DocumentView, EditDocumentInput } from "@hyperidle/domain-model";
import { createDocumentActions } from "../document-actions.js";
import { assembleSessionDocuments } from "../session-documents.js";
import { actionFor, ctxFor, seedTeam, writeDeps } from "./_helpers.js";

const NOW = "2026-01-01T00:00:00.000Z";

async function seedRunUser(
	db: HyperIdleDb,
	id: string,
	teamId: string | null,
	discipline: string | null = null,
): Promise<void> {
	await db.insert(users).values({
		id,
		kind: "ai",
		name: id,
		role: "member",
		status: "active",
		run: true,
		discipline,
		createdAt: NOW,
	});
	if (teamId) await db.insert(userTeams).values({ userId: id, teamId });
}

async function seedNamedAgentUser(
	db: HyperIdleDb,
	id: string,
	teamId: string | null,
): Promise<void> {
	await db.insert(users).values({
		id,
		kind: "ai",
		name: id,
		role: "member",
		status: "active",
		run: false,
		createdAt: NOW,
	});
	if (teamId) await db.insert(userTeams).values({ userId: id, teamId });
}

describe("memory scope for run rows", () => {
	test("run with discipline writes to factory scope; another team's run with same discipline gets it", async ({
		db,
	}) => {
		const teamA = "mem-rsc-team-a";
		const teamB = "mem-rsc-team-b";
		await seedTeam(db, teamA);
		await seedTeam(db, teamB);

		const runA = "run-rsc-frontend-a";
		const runB = "run-rsc-frontend-b";
		await seedRunUser(db, runA, teamA, "frontend");
		await seedRunUser(db, runB, teamB, "frontend");

		const deps = writeDeps({ openParent: () => Promise.resolve({ exists: false }) });
		const actions = createDocumentActions(deps);
		const editDoc = actionFor<EditDocumentInput, DocumentView>(actions, "edit_document");

		// runA writes a memory with discipline:'frontend'
		const result = await editDoc.run(ctxFor(db, runA), {
			as: "memory",
			title: "Frontend patterns",
			body: "Use CSS modules.",
			discipline: "frontend",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const memId = result.data.document.id;
		expect(result.data.document).toMatchObject({
			scopeKind: "factory",
			scopeId: null,
			discipline: "frontend",
		});

		// runB (different team, same discipline) gets the memory via assembleSessionDocuments
		const bundleB = await assembleSessionDocuments(db, {
			agentId: runB,
			taskDescription: "",
			teamId: teamB,
			agentDiscipline: "frontend",
		});
		expect(new Set(bundleB.map((i) => i.id)).has(memId)).toBe(true);
	});

	test("frontend run's discipline memory is NOT returned to a backend run", async ({ db }) => {
		const teamA = "mem-rsc-team-c";
		await seedTeam(db, teamA);

		const frontendRun = "run-rsc-fe";
		const backendRun = "run-rsc-be";
		await seedRunUser(db, frontendRun, teamA, "frontend");
		await seedRunUser(db, backendRun, teamA, "backend");

		const deps = writeDeps({ openParent: () => Promise.resolve({ exists: false }) });
		const actions = createDocumentActions(deps);
		const editDoc = actionFor<EditDocumentInput, DocumentView>(actions, "edit_document");

		const result = await editDoc.run(ctxFor(db, frontendRun), {
			as: "memory",
			title: "Frontend only",
			body: "FE patterns.",
			discipline: "frontend",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const memId = result.data.document.id;

		const bundle = await assembleSessionDocuments(db, {
			agentId: backendRun,
			taskDescription: "",
			teamId: teamA,
			agentDiscipline: "backend",
		});
		expect(new Set(bundle.map((i) => i.id)).has(memId)).toBe(false);
	});

	test("run without discipline writes to team scope; run in same team gets it", async ({ db }) => {
		const teamA = "mem-rsc-team-d";
		const teamB = "mem-rsc-team-e";
		await seedTeam(db, teamA);
		await seedTeam(db, teamB);

		const runInTeamA = "run-rsc-nd-a";
		const runInTeamA2 = "run-rsc-nd-a2";
		const runInTeamB = "run-rsc-nd-b";
		await seedRunUser(db, runInTeamA, teamA, null);
		await seedRunUser(db, runInTeamA2, teamA, null);
		await seedRunUser(db, runInTeamB, teamB, null);

		const deps = writeDeps({ openParent: () => Promise.resolve({ exists: false }) });
		const actions = createDocumentActions(deps);
		const editDoc = actionFor<EditDocumentInput, DocumentView>(actions, "edit_document");

		const result = await editDoc.run(ctxFor(db, runInTeamA), {
			as: "memory",
			title: "Team note",
			body: "Team A context.",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const memId = result.data.document.id;
		expect(result.data.document).toMatchObject({ scopeKind: "team", scopeId: teamA });

		const privateDoc = await editDoc.run(ctxFor(db, runInTeamA), {
			title: "Existing private note",
			scopeKind: "user",
		});
		if (!privateDoc.ok) throw new Error(JSON.stringify(privateDoc.problems));
		expect(
			await editDoc.run(ctxFor(db, runInTeamA), {
				id: privateDoc.data.document.id,
				as: "memory",
				body: "Updated team context.",
			}),
		).toMatchObject({
			ok: true,
			data: { document: { scopeKind: "team", scopeId: teamA } },
		});

		// Same team run gets it
		const bundleA2 = await assembleSessionDocuments(db, {
			agentId: runInTeamA2,
			taskDescription: "",
			teamId: teamA,
		});
		expect(new Set(bundleA2.map((i) => i.id)).has(memId)).toBe(true);

		// Different team run doesn't get it
		const bundleB = await assembleSessionDocuments(db, {
			agentId: runInTeamB,
			taskDescription: "",
			teamId: teamB,
		});
		expect(new Set(bundleB.map((i) => i.id)).has(memId)).toBe(false);
	});

	test("named agent writes memory to user scope (private — not returned to other runs)", async ({
		db,
	}) => {
		const teamA = "mem-rsc-team-f";
		await seedTeam(db, teamA);

		const namedAgent = "named-rsc-agent-f";
		const otherRun = "run-rsc-other-f";
		await seedNamedAgentUser(db, namedAgent, teamA);
		await seedRunUser(db, otherRun, teamA, null);

		const deps = writeDeps({ openParent: () => Promise.resolve({ exists: false }) });
		const actions = createDocumentActions(deps);
		const editDoc = actionFor<EditDocumentInput, DocumentView>(actions, "edit_document");

		const result = await editDoc.run(ctxFor(db, namedAgent), {
			as: "memory",
			title: "My private note",
			body: "Private.",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const memId = result.data.document.id;
		// Named agent memory is user-scoped (documentAs => 'memory')
		expect(result.data.document.as).toBe("memory");

		// Other run in same team does NOT get it
		const bundle = await assembleSessionDocuments(db, {
			agentId: otherRun,
			taskDescription: "",
			teamId: teamA,
		});
		expect(new Set(bundle.map((i) => i.id)).has(memId)).toBe(false);
	});
});

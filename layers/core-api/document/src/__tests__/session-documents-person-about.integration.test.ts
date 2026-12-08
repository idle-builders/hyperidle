/**
 * Person About doc loading: a person's agent_file is returned when personIds
 * includes the person; an AI's identity file is never confused with a person's
 * About; without personIds no person About docs are returned.
 */
import { documents, type HyperIdleDb, users } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { DocumentRow, SearchDocumentsInput } from "@hyperidle/domain-model";
import { createDocumentActions } from "../document-actions.js";
import { assembleSessionDocuments } from "../session-documents.js";
import { actionFor, ctxFor, writeDeps } from "./_helpers.js";

const NOW = "2026-01-01T00:00:00.000Z";

async function seedUser(
	db: HyperIdleDb,
	id: string,
	kind: "human" | "ai" = "human",
): Promise<void> {
	await db.insert(users).values({
		id,
		kind,
		name: id,
		role: "member",
		status: "active",
		createdAt: NOW,
	});
}

async function seedAgentFile(
	db: HyperIdleDb,
	id: string,
	parentId: string,
	title: string,
	body: string,
	scopeKind: "user" | "factory" = "user",
): Promise<void> {
	await db.insert(documents).values({
		id,
		scopeKind,
		scopeId: scopeKind === "user" ? parentId : null,
		title,
		body,
		format: "markdown",
		status: "active",
		slot: "agent_file",
		parentKind: "agent",
		parentId,
		position: 0,
		version: 1,
		updatedBy: "seed",
		createdAt: NOW,
		updatedAt: NOW,
	});
}

describe("assembleSessionDocuments — person About docs", () => {
	test("returns person About doc when personIds includes the person", async ({ db }) => {
		const personId = "person-about-test-1";
		const agentId = "agent-about-test-1";
		await seedUser(db, personId, "human");
		await seedUser(db, agentId, "ai");
		await seedAgentFile(db, `about-${personId}`, personId, `About ${personId}`, "Works on design.");

		const bundle = await assembleSessionDocuments(db, {
			agentId,
			taskDescription: "",
			personIds: [personId],
		});

		const ids = new Set(bundle.map((i) => i.id));
		expect(ids.has(`about-${personId}`)).toBe(true);
	});

	test("does NOT return person About doc when personIds is absent", async ({ db }) => {
		const personId = "person-about-test-2";
		const agentId = "agent-about-test-2";
		await seedUser(db, personId, "human");
		await seedUser(db, agentId, "ai");
		await seedAgentFile(db, `about-${personId}`, personId, `About ${personId}`, "Works on design.");

		const bundle = await assembleSessionDocuments(db, {
			agentId,
			taskDescription: "",
		});

		const ids = new Set(bundle.map((i) => i.id));
		expect(ids.has(`about-${personId}`)).toBe(false);
	});

	test("loads only human About docs from the supplied people", async ({ db }) => {
		const personId = "person-about-test-3";
		const aiId = "ai-about-test-3";
		const sharedAiId = "shared-ai-about-test";
		await seedUser(db, personId, "human");
		await seedUser(db, aiId, "ai");
		await seedUser(db, sharedAiId, "ai");
		await seedAgentFile(db, "person-about", personId, "About Pat", "Person note.");
		await seedAgentFile(db, "ai-identity", aiId, "AI identity", "AI note.");
		await seedAgentFile(
			db,
			"shared-identity",
			sharedAiId,
			"Shared identity",
			"AI note.",
			"factory",
		);
		const search = actionFor<SearchDocumentsInput, DocumentRow[]>(
			createDocumentActions(writeDeps()),
			"search_documents",
		);
		const ctx = ctxFor(db, "another-agent");
		expect(
			await search.run(ctx, { forSession: { about: "", people: [personId, aiId] } }),
		).toMatchObject({ ok: true, data: [{ id: "person-about" }] });
		expect(await search.run(ctx, { forSession: { about: "" } })).toEqual({ ok: true, data: [] });
	});

	test("archived person About doc is excluded", async ({ db }) => {
		const personId = "person-about-test-4";
		const agentId = "agent-about-test-4";
		await seedUser(db, personId, "human");
		await seedUser(db, agentId, "ai");
		await db.insert(documents).values({
			id: `about-${personId}`,
			scopeKind: "user",
			scopeId: personId,
			title: `About ${personId}`,
			body: "Archived.",
			format: "markdown",
			status: "archived",
			slot: "agent_file",
			parentKind: "agent",
			parentId: personId,
			position: 0,
			version: 1,
			updatedBy: "seed",
			createdAt: NOW,
			updatedAt: NOW,
		});

		const bundle = await assembleSessionDocuments(db, {
			agentId,
			taskDescription: "",
			personIds: [personId],
		});

		const ids = new Set(bundle.map((i) => i.id));
		expect(ids.has(`about-${personId}`)).toBe(false);
	});

	test("multiple people: all About docs are returned", async ({ db }) => {
		const person1 = "person-multi-1";
		const person2 = "person-multi-2";
		const agentId = "agent-multi-1";
		await seedUser(db, person1, "human");
		await seedUser(db, person2, "human");
		await seedUser(db, agentId, "ai");
		await seedAgentFile(db, `about-${person1}`, person1, `About ${person1}`, "Person 1.");
		await seedAgentFile(db, `about-${person2}`, person2, `About ${person2}`, "Person 2.");

		const bundle = await assembleSessionDocuments(db, {
			agentId,
			taskDescription: "",
			personIds: [person1, person2],
		});

		const ids = new Set(bundle.map((i) => i.id));
		expect(ids.has(`about-${person1}`)).toBe(true);
		expect(ids.has(`about-${person2}`)).toBe(true);
	});
});

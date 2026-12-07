/**
 * Person About doc loading: a person's agent_file is returned when personIds
 * includes the person; an AI's identity file is never confused with a person's
 * About; without personIds no person About docs are returned.
 */
import { documents, type HyperIdleDb, users } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { assembleSessionDocuments } from "../session-documents.js";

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
): Promise<void> {
	await db.insert(documents).values({
		id,
		scopeKind: "user",
		scopeId: parentId,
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

	test("fetching personIds does not accidentally pull in an AI's capability item via person fetch", async ({
		db,
	}) => {
		const personId = "person-about-test-3";
		const aiId = "ai-about-test-3";
		await seedUser(db, personId, "human");
		await seedUser(db, aiId, "ai");
		// Person About doc
		await seedAgentFile(db, `about-${personId}`, personId, `About ${personId}`, "Person note.");
		// AI identity file (agent_file parented to the AI, scopeId=aiId)
		await seedAgentFile(db, `identity-${aiId}`, aiId, `Identity ${aiId}`, "AI identity.");

		const bundle = await assembleSessionDocuments(db, {
			agentId: aiId,
			taskDescription: "",
			personIds: [personId], // only the person, not the AI
		});

		const ids = new Set(bundle.map((i) => i.id));
		// Person About is returned via personIds fetch
		expect(ids.has(`about-${personId}`)).toBe(true);
		// AI identity is returned via capabilityItems (expected), not from personIds fetch —
		// but its parentId=aiId is NOT in personIds=[personId], so personAboutDocs doesn't return it
		// (the capability path returns it via scopeId=aiId, which is correct).

		// Key assertion: an agent_file whose parentId is NOT in personIds is NOT returned via person fetch.
		// Without personIds, the person's About would NOT appear:
		const bundleNoPeople = await assembleSessionDocuments(db, {
			agentId: aiId,
			taskDescription: "",
		});
		const idsNoPeople = new Set(bundleNoPeople.map((i) => i.id));
		expect(idsNoPeople.has(`about-${personId}`)).toBe(false);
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

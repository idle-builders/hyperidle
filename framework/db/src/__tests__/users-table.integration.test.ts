import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { eq } from "drizzle-orm";
import { type NewUser, users } from "../schema.js";

const NOW = new Date().toISOString();

describe("users table", () => {
	test("inserts an AI user with kind defaulting to ai", async ({ db }) => {
		const aiUser: NewUser = {
			id: "u-test-ai",
			name: "Builder Bot",
			role: "builder",
			status: "active",
			createdAt: NOW,
		};

		await db.insert(users).values(aiUser);

		const rows = await db.select().from(users).where(eq(users.id, "u-test-ai"));
		expect(rows[0]).toMatchObject({ kind: "ai" });
	});
});

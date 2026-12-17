/**
 * Pure-schema unit tests for the session module's declarations — `SessionRowSchema`.
 */

import { describe, expect, it } from "vitest";
import { SessionRowSchema } from "../actions/session.js";

describe("SessionRowSchema", () => {
	const row = {
		id: "s1",
		agentId: "a1",
		taskId: "t1",
		threadId: null,
		startedAt: "2026-09-22T00:00:00.000Z",
		endedAt: null,
		state: "active",
		outcome: null,
		routineId: null,
		notes: null,
		modelTier: "workhorse",
		sourceKind: "task",
	};

	it("parses a full row", () => {
		expect(SessionRowSchema.safeParse(row).success).toBe(true);
	});

	it("accepts a null sourceKind — the column is nullable", () => {
		expect(SessionRowSchema.safeParse({ ...row, sourceKind: null }).success).toBe(true);
	});

	it("rejects a modelTier outside MODEL_TIERS", () => {
		expect(SessionRowSchema.safeParse({ ...row, modelTier: "genius" }).success).toBe(false);
	});
});

/**
 * The clientKey passed to send_message must be ≤128 characters (the
 * domain-model validation). Realistic max-length values for every field
 * that goes into a notice clientKey stay under that limit.
 */
import { describe, expect, test } from "vitest";

const CLIENT_KEY_MAX = 128;

// A UUID is the longest realistic agentId (36 chars).
const MAX_AGENT_ID = "a".repeat(36);
// A thread streamId looks like "thread:<id>" where the id is a 20-char nanoid.
const MAX_STREAM_ID = `thread:${"b".repeat(20)}`;

describe("run_failed_permanently notice clientKey", () => {
	test("rfp:<streamId>:<agentId> is ≤128 chars with max-length inputs", () => {
		const key = `rfp:${MAX_STREAM_ID}:${MAX_AGENT_ID}`;
		expect(key.length).toBeLessThanOrEqual(CLIENT_KEY_MAX);
	});
});

describe("agent_run_admission_failed notice clientKey", () => {
	test("raf:<streamId>:<agentId> is ≤128 chars with max-length inputs", () => {
		const key = `raf:${MAX_STREAM_ID}:${MAX_AGENT_ID}`;
		expect(key.length).toBeLessThanOrEqual(CLIENT_KEY_MAX);
	});
});

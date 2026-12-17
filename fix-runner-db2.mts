/**
 * Fix runner DB while runner is stopped.
 * Writes current agent keys with movedAway=0 so runner starts held:2.
 */
import { createPgliteRunnerDb, agentRunnerKeys } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";

const S = process.env.S!;
const CLAUDE_ID = "a0e3ede2-0ac5-4e5e-9838-3f3b4ba34c99";
const CODEX_ID = "c3e69cb8-2103-4bb2-a5b4-684886bd9605";
// Keys from last successful collab-setup.mts rotation
const CLAUDE_KEY = "dabc402d8c575f9577d5f8a2fdd9612936bb70d89ffa1893b72c7774fafdc0b4";
const CODEX_KEY = "e2af462cf1fe04f3bafed23cc0f28f06fba56dd91ab783c3339ec91eea9792e9";

const path = `${S}/runner/runner-pg`;
console.log("Opening runner DB at", path);

const h = await createPgliteRunnerDb(path);
const db = h.db;

// Update Claude
await db.update(agentRunnerKeys)
  .set({ agentKey: CLAUDE_KEY, movedAway: 0 })
  .where(eq(agentRunnerKeys.agentId, CLAUDE_ID));

// Update Codex
await db.update(agentRunnerKeys)
  .set({ agentKey: CODEX_KEY, movedAway: 0 })
  .where(eq(agentRunnerKeys.agentId, CODEX_ID));

// Verify within-process
const rows = await db.select().from(agentRunnerKeys);
console.log("After write:", JSON.stringify(rows.map(r => ({
  id: r.agentId.slice(0, 8),
  key: r.agentKey.slice(0, 12),
  away: r.movedAway
}))));

// Force a checkpoint before close
await db.execute("CHECKPOINT");
console.log("Checkpoint done");

await h.close();
console.log("DB closed - should be persisted now");

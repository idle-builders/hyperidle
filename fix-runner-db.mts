import { createPgliteRunnerDb, agentRunnerKeys } from "@hyperidle/runner-db";
import { persistAgentRunnerKey } from "@hyperidle/run-orchestration";
import { eq } from "drizzle-orm";

const S = process.env.S!;
const handle = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const db = handle.db;

console.log("Before:");
const before = await db.select().from(agentRunnerKeys);
for (const r of before) {
  console.log(`  agentId=${r.agentId.slice(0,8)} key=${r.agentKey.slice(0,12)} movedAway=${r.movedAway}`);
}

// Persist new keys (clears movedAway)
await persistAgentRunnerKey(db, "a0e3ede2-0ac5-4e5e-9838-3f3b4ba34c99", "dabc402d8c575f9577d5f8a2fdd9612936bb70d89ffa1893b72c7774fafdc0b4");
await persistAgentRunnerKey(db, "c3e69cb8-2103-4bb2-a5b4-684886bd9605", "e2af462cf1fe04f3bafed23cc0f28f06fba56dd91ab783c3339ec91eea9792e9");

console.log("After write:");
const after = await db.select().from(agentRunnerKeys);
for (const r of after) {
  console.log(`  agentId=${r.agentId.slice(0,8)} key=${r.agentKey.slice(0,12)} movedAway=${r.movedAway}`);
}

await handle.close();
console.log("Done - closed DB");

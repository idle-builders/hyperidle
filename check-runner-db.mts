import { createPgliteRunnerDb } from "@hyperidle/runner-db";
import { agentRunnerKeys } from "@hyperidle/runner-db";

const S = process.env.S!;
const handle = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const db = handle.db;
const rows = await db.select().from(agentRunnerKeys);
console.log("agent_runner_keys rows:");
for (const row of rows) {
  console.log(`  agentId=${row.agentId.slice(0,8)} key=${row.agentKey.slice(0,12)} movedAway=${row.movedAway}`);
}
await handle.close();

import { createPgliteRunnerDb, agentRunnerKeys } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";

const S = process.env.S!;
const path = `${S}/runner/runner-pg`;

// Step 1: Open and read
const h1 = await createPgliteRunnerDb(path);
const rows = await h1.db.select().from(agentRunnerKeys);
console.log("Read:", JSON.stringify(rows.map(r => ({id: r.agentId.slice(0,8), key: r.agentKey.slice(0,12), away: r.movedAway}))));
await h1.close();
console.log("Closed h1");

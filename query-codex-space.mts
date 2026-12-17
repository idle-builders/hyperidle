import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const db_path = "/private/tmp/claude-501/-Users-tg-hyperidle/688772ce-9a52-4a8a-b1c6-333cd8c17a32/scratchpad/collab-run/runner/runner-pg";
const h = await createPgliteRunnerDb(db_path);
const schema = await h.db.execute("SELECT column_name FROM information_schema.columns WHERE table_name = 'agent_run_config' ORDER BY ordinal_position");
console.log("agent_run_config columns:", JSON.stringify((schema.rows as any[]).map((r: any) => r.column_name)));
const all = await h.db.execute("SELECT * FROM agent_run_config");
console.log("configs:", JSON.stringify(all.rows));
await h.close();

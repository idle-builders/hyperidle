import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const S = process.env.S!;
const h = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const r = await h.db.execute(`
  SELECT * FROM agent_session_requests 
  WHERE agent_id = 'c3e69cb8-2103-4bb2-a5b4-684886bd9605' 
  ORDER BY created_at DESC LIMIT 1
`);
console.log(JSON.stringify(r.rows, null, 2));
await h.close();

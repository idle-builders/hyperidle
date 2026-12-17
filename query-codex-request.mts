import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const S = process.env.S!;
const h = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const r = await h.db.execute(`
  SELECT * FROM agent_session_requests WHERE id = '272bde12-19ab-4c5d-b706-27da41a5d41e'
`);
console.log(JSON.stringify(r.rows[0], null, 2));
await h.close();

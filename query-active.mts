import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const S = process.env.S!;
const h = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const sessions = await h.db.execute(`
  SELECT id, agent_id, state, outcome, started_at FROM sessions 
  ORDER BY started_at DESC LIMIT 5
`);
console.log("Sessions:", JSON.stringify((sessions.rows as any[]).map((r: any) => ({
  id: (r.id as string).slice(0,8),
  agent: (r.agent_id as string)?.slice(0,8),
  state: r.state,
  started: r.started_at
}))));
const requests = await h.db.execute(`
  SELECT id, agent_id, status, idempotency_key, attempt_count, session_id 
  FROM agent_session_requests 
  ORDER BY created_at DESC LIMIT 5
`);
console.log("Requests:", JSON.stringify((requests.rows as any[]).map((r: any) => ({
  id: (r.id as string).slice(0,8),
  agent: (r.agent_id as string)?.slice(0,8),
  status: r.status,
  key: (r.idempotency_key as string)?.slice(-20),
  attempts: r.attempt_count,
  session: (r.session_id as string)?.slice(0,8)
}))));
await h.close();

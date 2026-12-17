import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const S = process.env.S!;
const h = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const r = await h.db.execute(`
  SELECT id, agent_id, status, idempotency_key, source_id, source_kind, session_id, attempt_count
  FROM agent_session_requests WHERE agent_id = 'c3e69cb8-2103-4bb2-a5b4-684886bd9605'
  ORDER BY created_at DESC
`);
console.log(JSON.stringify((r.rows as any[]).map((row: any) => ({
  id: (row.id as string).slice(0,8),
  status: row.status,
  ikey: row.idempotency_key,
  source_id: (row.source_id as string).slice(0,8),
  session: (row.session_id as string)?.slice(0,8),
  attempts: row.attempt_count
}))));
await h.close();

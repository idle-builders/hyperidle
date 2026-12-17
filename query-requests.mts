import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const S = process.env.S!;
const db_path = `${S}/runner/runner-pg`;
const h = await createPgliteRunnerDb(db_path);

const requests = await h.db.execute(`
  SELECT id, agent_id, task_id, status, claim_expires_at, attempt_count, error_code, error_message, 
         source_kind, session_id, source_correlation_json
  FROM agent_session_requests 
  ORDER BY created_at DESC LIMIT 10
`);
console.log("Requests:", JSON.stringify((requests.rows as any[]).map((r: any) => ({
  id: (r.id as string)?.slice(0,8),
  agent: (r.agent_id as string)?.slice(0,8),
  task: (r.task_id as string)?.slice(0,8),
  status: r.status,
  attempts: r.attempt_count,
  error: r.error_code,
  source: r.source_kind,
  session: (r.session_id as string)?.slice(0,8),
  corr: r.source_correlation_json ? JSON.parse(r.source_correlation_json as string) : null
}))));

await h.close();

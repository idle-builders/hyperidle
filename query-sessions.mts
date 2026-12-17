import { createPgliteRunnerDb } from "@hyperidle/runner-db";
const db_path = "/private/tmp/claude-501/-Users-tg-hyperidle/688772ce-9a52-4a8a-b1c6-333cd8c17a32/scratchpad/collab-run/runner/runner-pg";
const h = await createPgliteRunnerDb(db_path);

// Check all sessions
const sessions = await h.db.execute("SELECT id, agent_id, task_id, state, outcome, source_kind FROM sessions ORDER BY started_at DESC LIMIT 10");
console.log("Sessions:", JSON.stringify((sessions.rows as any[]).map((r: any) => ({
  id: (r.id as string).slice(0,8),
  agent: (r.agent_id as string)?.slice(0,8),
  task: (r.task_id as string)?.slice(0,8),
  state: r.state,
  outcome: r.outcome,
  kind: r.source_kind
}))));

// Check agent_session_requests
const requests_schema = await h.db.execute("SELECT column_name FROM information_schema.columns WHERE table_name = 'agent_session_requests' ORDER BY ordinal_position");
console.log("agent_session_requests columns:", JSON.stringify((requests_schema.rows as any[]).map((r: any) => r.column_name)));
const requests = await h.db.execute("SELECT * FROM agent_session_requests ORDER BY created_at DESC LIMIT 5");
console.log("Requests:", JSON.stringify((requests.rows as any[]).map((r: any) => ({id: (r.id as string)?.slice(0,8), agent: (r.agent_id as string)?.slice(0,8), state: r.state, reason: r.reason}))));
await h.close();

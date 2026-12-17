/**
 * Fix Codex harness: set harness_type='codex' and insert a fresh pending retry request.
 * Run while runner is stopped.
 */
import { createPgliteRunnerDb, agentRunConfig } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { randomUUID } from "node:crypto";

const S = process.env.S!;
const CODEX_ID = "c3e69cb8-2103-4bb2-a5b4-684886bd9605";
const INBOX_ITEM_ID = "1d909dfe-3a68-4170-9dd5-8542ae68bdec";
// server session id from the first attempt, so the server session is shared
const SERVER_SESSION_ID = "fe534a62-8298-4b9e-9fc9-729788fc2517";

const h = await createPgliteRunnerDb(`${S}/runner/runner-pg`);
const db = h.db;

// 1. Fix harness_type for Codex
await db
  .update(agentRunConfig)
  .set({ harnessType: "codex" })
  .where(eq(agentRunConfig.agentUserId, CODEX_ID));
console.log("Set harness_type=codex for Codex agent");

// 2. Confirm
const cfg = await db.select().from(agentRunConfig).where(eq(agentRunConfig.agentUserId, CODEX_ID));
console.log("agent_run_config:", JSON.stringify(cfg.map(r => ({ harness: r.harnessType, space: r.spacePath?.slice(-20) }))));

// 3. Get the existing completed request to copy its payload
const existing = await db.execute(`
  SELECT * FROM agent_session_requests
  WHERE agent_id = '${CODEX_ID}'
  ORDER BY created_at DESC LIMIT 1
`);
const row = (existing.rows as any[])[0] as Record<string, unknown>;
if (!row) throw new Error("No existing Codex request found");
console.log("Existing request:", row.id, "status:", row.status, "attempt:", row.attempt_count);

// 4. Insert fresh pending retry request
const now = new Date().toISOString();
const newId = randomUUID();
const newKey = `inbox:${INBOX_ITEM_ID}:retry:2`;

await db.execute(`
  INSERT INTO agent_session_requests (
    id, source_kind, source_id, stream_id, task_id, agent_id, team_id, user_id,
    prompt_mode, payload_json, source_correlation_json, idempotency_key,
    status, claimed_by, claimed_at, claim_expires_at, claim_token,
    session_id, termination_reason, termination_requested_at, termination_requested_by,
    error_code, error_message, previous_error, attempt_count, retry_after,
    server_session_id, created_at, updated_at
  ) VALUES (
    '${newId}',
    '${row.source_kind}',
    '${row.source_id}',
    '${row.stream_id}',
    '${row.task_id}',
    '${row.agent_id}',
    ${row.team_id ? `'${row.team_id}'` : "NULL"},
    '${row.user_id}',
    '${row.prompt_mode}',
    '${(row.payload_json as string).replace(/'/g, "''")}',
    '${(row.source_correlation_json as string).replace(/'/g, "''")}',
    '${newKey}',
    'pending',
    NULL, NULL, NULL, NULL,
    NULL, NULL, NULL, NULL,
    NULL, NULL, NULL,
    2,
    NULL,
    '${SERVER_SESSION_ID}',
    '${now}',
    '${now}'
  )
`);
console.log("Inserted pending request:", newId, "key:", newKey);

// Verify
const pending = await db.execute(`SELECT id, status, idempotency_key, attempt_count FROM agent_session_requests WHERE id = '${newId}'`);
console.log("Pending row:", JSON.stringify(pending.rows[0]));

await db.execute("CHECKPOINT");
console.log("CHECKPOINT done");
await h.close();
console.log("Done - restart runner to dispatch Codex with codex binary");

-- Carry the first attempt's server session ID across retries.
-- server_session_id: when set, later retry attempts report to this existing server
-- session rather than creating a new one, so the team sees one session per run.
ALTER TABLE "agent_session_requests"
  ADD COLUMN "server_session_id" text,
  ADD COLUMN "previous_error" text;

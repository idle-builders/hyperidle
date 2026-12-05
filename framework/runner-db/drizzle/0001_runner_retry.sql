-- Add retry columns to agent_session_requests.
-- attempt_count: how many times this run has been attempted (0 = first attempt).
-- retry_after: when the runner may next attempt this row (NULL = now is fine).
ALTER TABLE "agent_session_requests"
  ADD COLUMN "attempt_count" integer DEFAULT 0 NOT NULL;
--> statement-breakpoint
ALTER TABLE "agent_session_requests"
  ADD COLUMN "retry_after" text;
--> statement-breakpoint
CREATE INDEX "agent_session_requests_retry_after_idx"
  ON "agent_session_requests" ("retry_after");

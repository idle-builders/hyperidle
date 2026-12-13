-- Reports that could not be delivered to the server are queued here and retried with backoff.
-- sessionId is the primary key: a later report for the same session replaces the earlier one.
CREATE TABLE "pending_session_reports" (
	"session_id" text PRIMARY KEY NOT NULL,
	"agent_id" text NOT NULL,
	"payload_json" text NOT NULL,
	"created_at" text NOT NULL,
	"next_retry_at" text NOT NULL,
	"attempt_count" integer NOT NULL DEFAULT 0
);

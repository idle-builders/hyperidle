-- Migration 0120: add 'stop' as a valid inbox reason.
-- A stop_session action inserts a row with reason='stop' carrying the session id.
-- PGlite (and standard Postgres) require dropping and re-adding a named CHECK constraint.

ALTER TABLE "inbox" DROP CONSTRAINT "inbox_reason_ck";
--> statement-breakpoint
ALTER TABLE "inbox" ADD CONSTRAINT "inbox_reason_ck"
  CHECK ("reason" IN ('subscription', 'message', 'task_run', 'task_stop', 'review_answered', 'stop'));

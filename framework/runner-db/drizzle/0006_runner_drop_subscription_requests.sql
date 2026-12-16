-- Migration 0006: drop pending agent_session_requests whose source_kind was 'subscription'.
-- After migration 0125 on the app DB, subscriptions no longer exist — these rows would
-- reference a source that can never be re-fetched, so they must be cleared before runner
-- restart to prevent spurious retries.
DELETE FROM "agent_session_requests" WHERE "source_kind" = 'subscription' AND "status" = 'pending';

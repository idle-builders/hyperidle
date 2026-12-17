-- Only the claude-code and codex harnesses exist. Agents pinned to opencode or
-- cursor-agent point at an adapter that is never registered, so every run
-- would fail with "no eligible harness". They move to codex.
--
-- Resume hands the last session's native id to the agent's harness, and codex
-- cannot resume an opencode or cursor session, so those ids are cleared first.
-- Queued review resumes carry their own native ID in payload_json. Clearing
-- the session row alone leaves them runnable with an ID Codex can't resume.
UPDATE "agent_session_requests"
SET "status" = 'failed',
	"claimed_by" = NULL,
	"claimed_at" = NULL,
	"claim_expires_at" = NULL,
	"claim_token" = NULL,
	"error_code" = 'HARNESS_SESSION_RETIRED',
	"error_message" = 'The original session used a retired harness and cannot be resumed.',
	"updated_at" = to_char(CURRENT_TIMESTAMP AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')
WHERE "source_kind" = 'review_resume'
	AND "status" IN ('pending', 'claimed')
	AND "agent_id" IN (
		SELECT "agent_user_id" FROM "agent_run_config"
		WHERE "harness_type" IN ('opencode', 'cursor-agent')
	);
--> statement-breakpoint
UPDATE "sessions"
SET "harness_session_id" = NULL
WHERE "agent_id" IN (
	SELECT "agent_user_id" FROM "agent_run_config"
	WHERE "harness_type" IN ('opencode', 'cursor-agent')
);
--> statement-breakpoint
-- The model goes to NULL: an opencode or cursor model id is not one codex can
-- serve. NULL means codex's own default until the owner picks a codex model.
-- Model options go too — the old model declared them.
UPDATE "agent_run_config"
SET "harness_type" = 'codex',
    "model_id" = NULL,
    "model_provider" = NULL,
    "model_options_json" = NULL
WHERE "harness_type" IN ('opencode', 'cursor-agent');

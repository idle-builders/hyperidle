-- Migration 0125: replace subscriptions with follows + workflows.
--
-- subscriptions held both person notification rules (event-based) and
-- team-owned scheduled triggers. These are now two separate tables:
--   follows   — person notification rules (event NOT NULL, person-only)
--   workflows — team-owned automation (event XOR schedule, fires as SYSTEM_ACTOR_ID)
--
-- inbox.subscription_id → inbox.follow_id
-- inbox reason 'subscription' → 'follow'
-- doc_parent_kind_ck: 'subscription' → 'workflow'

-- Guard: fail if any human row has a schedule (should be impossible) or
-- if any human row has a prompt doc (agent-only feature).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM subscriptions s
    JOIN users u ON u.id = s.user_id AND u.kind = 'human'
    WHERE s.schedule IS NOT NULL
  ) THEN
    RAISE EXCEPTION 'Migration 0125 blocked: a human subscription has a schedule';
  END IF;
  IF EXISTS (
    SELECT 1 FROM subscriptions s
    JOIN users u ON u.id = s.user_id AND u.kind = 'human'
    JOIN documents d ON d.parent_kind = 'subscription' AND d.parent_id = s.id
  ) THEN
    RAISE EXCEPTION 'Migration 0125 blocked: a human subscription has a prompt document';
  END IF;
END $$;
--> statement-breakpoint

-- 1. Create follows table.
CREATE TABLE "follows" (
	"id" text PRIMARY KEY,
	"user_id" text NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"event" text NOT NULL,
	"object_id" text,
	"paused" boolean NOT NULL DEFAULT false,
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL,
	CONSTRAINT "follows_event_ck" CHECK ("event" IN (
		'task.created', 'task.changed',
		'thread.created', 'thread.message', 'thread.changed',
		'document.created', 'document.changed',
		'user.created', 'user.changed',
		'review.raised_for_me', 'mention.of_me', 'started.done_or_stuck', 'followed.changed'
	)),
	CONSTRAINT "follows_object_ck" CHECK (
		"object_id" IS NULL OR "event" NOT IN (
			'review.raised_for_me', 'mention.of_me', 'started.done_or_stuck', 'followed.changed'
		)
	)
);
--> statement-breakpoint
CREATE INDEX "follows_user_idx" ON "follows" ("user_id");
--> statement-breakpoint
CREATE INDEX "follows_event_idx" ON "follows" ("event");
--> statement-breakpoint

-- 2. Create workflows table.
CREATE TABLE "workflows" (
	"id" text PRIMARY KEY,
	"team_id" text NOT NULL REFERENCES "teams"("id") ON DELETE CASCADE,
	"name" text NOT NULL,
	"event" text,
	"filter" text,
	"schedule" text,
	"paused" boolean NOT NULL DEFAULT false,
	"next_run_at" text,
	"steps" text NOT NULL,
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL,
	CONSTRAINT "workflows_trigger_ck" CHECK (("event" IS NULL) <> ("schedule" IS NULL)),
	CONSTRAINT "workflows_event_ck" CHECK ("event" IS NULL OR "event" IN (
		'task.created', 'task.changed',
		'thread.created', 'thread.message', 'thread.changed',
		'document.created', 'document.changed',
		'user.created', 'user.changed'
	)),
	CONSTRAINT "workflows_next_run_ck" CHECK ("next_run_at" IS NULL OR "schedule" IS NOT NULL)
);
--> statement-breakpoint
CREATE INDEX "workflows_team_idx" ON "workflows" ("team_id");
--> statement-breakpoint
CREATE INDEX "workflows_event_idx" ON "workflows" ("event") WHERE "event" IS NOT NULL;
--> statement-breakpoint

-- 3. Add follow_id to inbox.
ALTER TABLE "inbox" ADD COLUMN "follow_id" text REFERENCES "follows"("id") ON DELETE CASCADE;
--> statement-breakpoint

-- 4. Copy person subscriptions → follows (same id, keeps existing event/object follows).
INSERT INTO "follows" ("id", "user_id", "event", "object_id", "paused", "created_at", "updated_at")
SELECT s.id, s.user_id, s.event, s.object_id, s.paused, s.created_at, s.updated_at
FROM subscriptions s
JOIN users u ON u.id = s.user_id AND u.kind = 'human';
--> statement-breakpoint

-- 5. Copy agent subscriptions → workflows (same id; resolve team; name from prompt doc title or trigger).
--    Unfiltered task.changed and thread.message rows are migrated paused (loop risk).
INSERT INTO "workflows" ("id", "team_id", "name", "event", "filter", "schedule", "paused", "next_run_at", "steps", "created_at", "updated_at")
SELECT
  s.id,
  COALESCE(
    (SELECT ut.team_id FROM user_teams ut WHERE ut.user_id = s.user_id ORDER BY ut.team_id LIMIT 1),
    (SELECT t.id FROM teams t WHERE t.is_global = TRUE LIMIT 1)
  ) AS team_id,
  COALESCE(
    (SELECT d.title FROM documents d WHERE d.parent_kind = 'subscription' AND d.parent_id = s.id LIMIT 1),
    CASE
      WHEN s.schedule IS NOT NULL THEN 'Scheduled: ' || s.schedule
      WHEN s.event   IS NOT NULL THEN 'On ' || s.event
      ELSE 'Unnamed workflow'
    END
  ) AS name,
  s.event,
  CASE WHEN s.object_id IS NOT NULL
    THEN json_build_object('objectId', s.object_id)::text
    ELSE NULL
  END AS filter,
  s.schedule,
  -- Unfiltered task.changed / thread.message rows are paused to avoid runaway loops after migration.
  CASE
    WHEN s.object_id IS NULL AND s.event IN ('task.changed', 'thread.message') THEN TRUE
    ELSE s.paused
  END AS paused,
  s.next_run_at,
  json_build_array(json_build_object('who', json_build_object('type', 'agent', 'agentId', s.user_id)))::text AS steps,
  s.created_at,
  s.updated_at
FROM subscriptions s
JOIN users u ON u.id = s.user_id AND u.kind = 'ai';
--> statement-breakpoint

-- 6. Re-parent prompt docs from subscription → workflow (same id, so parent_id is unchanged).
--    Drop doc_parent_kind_ck first: at 0124 it allows 'subscription' but not 'workflow'.
ALTER TABLE "documents" DROP CONSTRAINT "doc_parent_kind_ck";
--> statement-breakpoint
-- A workflow belongs to a team, so its prompt moves into that team's scope.
UPDATE "documents" d
SET "parent_kind" = 'workflow', "scope_kind" = 'team', "scope_id" = w."team_id"
FROM "workflows" w
WHERE d."parent_kind" = 'subscription' AND d."parent_id" = w."id";
--> statement-breakpoint
UPDATE "documents" SET "parent_kind" = 'workflow' WHERE "parent_kind" = 'subscription';
--> statement-breakpoint

-- 7. Re-kind plugin_contributions rows from 'subscription' → 'workflow'.
--    At this point the constraint only allows 'subscription', not 'workflow', so drop it first.
ALTER TABLE "plugin_contributions" DROP CONSTRAINT "plugin_contributions_kind_ck";
--> statement-breakpoint
UPDATE "plugin_contributions" SET "kind" = 'workflow' WHERE "kind" = 'subscription';
--> statement-breakpoint
ALTER TABLE "plugin_contributions" ADD CONSTRAINT "plugin_contributions_kind_ck"
	CHECK ("kind" IN ('agent', 'workflow', 'document'));
--> statement-breakpoint

-- 8. Drop old inbox_reason_ck before data migration (old constraint forbids 'follow').
ALTER TABLE "inbox" DROP CONSTRAINT "inbox_reason_ck";
--> statement-breakpoint

-- 9. Carry person inbox rows forward: reason 'subscription' → 'follow', follow_id = old subscription_id.
UPDATE "inbox"
SET "reason" = 'follow',
    "follow_id" = "subscription_id"
WHERE "reason" = 'subscription'
  AND "user_id" IN (SELECT id FROM users WHERE kind = 'human');
--> statement-breakpoint

-- 10. Delete agent inbox rows with reason 'subscription' (no follow_id to point to).
DELETE FROM "inbox"
WHERE "reason" = 'subscription'
  AND "user_id" IN (SELECT id FROM users WHERE kind = 'ai');
--> statement-breakpoint

-- 11a. Add new inbox_reason_ck: replace 'subscription' with 'follow'.
ALTER TABLE "inbox" ADD CONSTRAINT "inbox_reason_ck"
  CHECK ("reason" IN ('follow', 'message', 'task_run', 'task_stop', 'review_answered', 'stop'));
--> statement-breakpoint

-- 11b. Drop subscription_id from inbox (removes the FK referencing subscriptions).
ALTER TABLE "inbox" DROP COLUMN "subscription_id";
--> statement-breakpoint

-- 12. Drop subscriptions table.
DROP TABLE "subscriptions";
--> statement-breakpoint

-- 13. Re-add doc_parent_kind_ck with 'workflow' in place of 'subscription'.
--     (Dropped before step 6 to allow the UPDATE from 'subscription' to 'workflow'.)
ALTER TABLE "documents" ADD CONSTRAINT "doc_parent_kind_ck"
  CHECK ("parent_kind" IS NULL OR "parent_kind" IN (
    'document', 'task', 'thread', 'agent', 'workflow'
  ));

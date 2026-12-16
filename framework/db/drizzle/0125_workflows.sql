-- Migration 0125: replace subscriptions with follows + workflows.
--
-- subscriptions held both person notification rules (event-based) and
-- team-owned scheduled triggers. These are now two separate tables:
--   follows   — person notification rules (event NOT NULL)
--   workflows — team-owned automation (event XOR schedule, fires as SYSTEM_ACTOR_ID)
--
-- inbox.subscription_id → inbox.follow_id
-- inbox reason 'subscription' → 'follow'
-- doc_parent_kind_ck: 'subscription' → 'workflow'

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

-- 4. Delete inbox rows whose reason is 'subscription' — they reference the
--    subscriptions table which is about to be dropped, and 'subscription' is
--    no longer a valid inbox reason.
DELETE FROM "inbox" WHERE "reason" = 'subscription';
--> statement-breakpoint

-- 5. Update inbox reason check constraint: replace 'subscription' with 'follow'.
ALTER TABLE "inbox" DROP CONSTRAINT "inbox_reason_ck";
--> statement-breakpoint
ALTER TABLE "inbox" ADD CONSTRAINT "inbox_reason_ck"
  CHECK ("reason" IN ('follow', 'message', 'task_run', 'task_stop', 'review_answered', 'stop'));
--> statement-breakpoint

-- 6. Drop subscription_id from inbox (removes the FK referencing subscriptions).
ALTER TABLE "inbox" DROP COLUMN "subscription_id";
--> statement-breakpoint

-- 7. Drop subscriptions table.
DROP TABLE "subscriptions";
--> statement-breakpoint

-- 8. Update doc_parent_kind_ck: replace 'subscription' with 'workflow'.
ALTER TABLE "documents" DROP CONSTRAINT "doc_parent_kind_ck";
--> statement-breakpoint
ALTER TABLE "documents" ADD CONSTRAINT "doc_parent_kind_ck"
  CHECK ("parent_kind" IS NULL OR "parent_kind" IN (
    'document', 'task', 'thread', 'agent', 'workflow'
  ));

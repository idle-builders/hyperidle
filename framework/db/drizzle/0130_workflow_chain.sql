-- Migration 0130: a workflow is a chain of routines. Each step is its own row with a trigger, a
-- who and a prompt; the review machinery on tasks goes away.
CREATE TABLE "workflow_steps" (
	"id" text PRIMARY KEY NOT NULL,
	"workflow_id" text NOT NULL REFERENCES "workflows"("id") ON DELETE CASCADE,
	"position" integer NOT NULL,
	"who" text NOT NULL,
	"event" text,
	"filter" text,
	"schedule" text,
	"next_run_at" text,
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL,
	CONSTRAINT "workflow_steps_trigger_ck" CHECK ("event" IS NULL OR "schedule" IS NULL),
	CONSTRAINT "workflow_steps_next_run_ck" CHECK ("next_run_at" IS NULL OR "schedule" IS NOT NULL),
	CONSTRAINT "workflow_steps_event_ck" CHECK ("event" IS NULL OR "event" IN (
		'task.created', 'task.changed',
		'thread.created', 'thread.message', 'thread.changed',
		'document.created', 'document.changed',
		'user.created', 'user.changed'
	))
);
--> statement-breakpoint
CREATE INDEX "workflow_steps_workflow_idx" ON "workflow_steps" ("workflow_id", "position");
--> statement-breakpoint
-- The first step keeps the workflow's id, so its prompt document and plugin records still name it.
INSERT INTO "workflow_steps" ("id", "workflow_id", "position", "who", "event", "filter", "schedule", "next_run_at", "created_at", "updated_at")
SELECT w."id", w."id", 0, (w."steps"::jsonb -> 0 -> 'who')::text, w."event", w."filter", w."schedule", w."next_run_at", w."created_at", w."updated_at"
FROM "workflows" w;
--> statement-breakpoint
-- Later steps start by hand; a review step becomes an ordinary step.
INSERT INTO "workflow_steps" ("id", "workflow_id", "position", "who", "created_at", "updated_at")
SELECT w."id" || ':' || (s.ord - 1), w."id", s.ord - 1, (s.step -> 'who')::text, w."created_at", w."updated_at"
FROM "workflows" w, jsonb_array_elements(w."steps"::jsonb) WITH ORDINALITY AS s(step, ord)
WHERE s.ord > 1;
--> statement-breakpoint
ALTER TABLE "tasks" ADD COLUMN "workflow_step_id" text REFERENCES "workflow_steps"("id") ON DELETE SET NULL;
--> statement-breakpoint
UPDATE "tasks" t SET "workflow_step_id" = (
	SELECT s."id" FROM "workflow_steps" s
	WHERE s."workflow_id" = t."workflow_id" AND s."position" = COALESCE(t."workflow_step", 0)
)
WHERE t."workflow_id" IS NOT NULL;
--> statement-breakpoint
ALTER TABLE "tasks" DROP COLUMN "workflow_step";
--> statement-breakpoint
ALTER TABLE "tasks" DROP COLUMN "workflow_round";
--> statement-breakpoint
ALTER TABLE "tasks" DROP COLUMN "review_message_id";
--> statement-breakpoint
DROP INDEX IF EXISTS "workflows_event_idx";
--> statement-breakpoint
ALTER TABLE "workflows" DROP CONSTRAINT IF EXISTS "workflows_trigger_ck";
--> statement-breakpoint
ALTER TABLE "workflows" DROP CONSTRAINT IF EXISTS "workflows_event_ck";
--> statement-breakpoint
ALTER TABLE "workflows" DROP CONSTRAINT IF EXISTS "workflows_next_run_ck";
--> statement-breakpoint
ALTER TABLE "workflows" DROP COLUMN "event";
--> statement-breakpoint
ALTER TABLE "workflows" DROP COLUMN "filter";
--> statement-breakpoint
ALTER TABLE "workflows" DROP COLUMN "schedule";
--> statement-breakpoint
ALTER TABLE "workflows" DROP COLUMN "next_run_at";
--> statement-breakpoint
ALTER TABLE "workflows" DROP COLUMN "steps";

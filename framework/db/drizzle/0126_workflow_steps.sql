-- Migration 0126: a task goes through a workflow's steps; a workflow may start only by hand.
ALTER TABLE "tasks" ADD COLUMN "workflow_id" text REFERENCES "workflows"("id") ON DELETE SET NULL;
--> statement-breakpoint
ALTER TABLE "tasks" ADD COLUMN "workflow_step" integer;
--> statement-breakpoint
ALTER TABLE "tasks" ADD COLUMN "workflow_round" integer DEFAULT 0 NOT NULL;
--> statement-breakpoint
ALTER TABLE "workflows" DROP CONSTRAINT "workflows_trigger_ck";
--> statement-breakpoint
ALTER TABLE "workflows" ADD CONSTRAINT "workflows_trigger_ck" CHECK ("event" IS NULL OR "schedule" IS NULL);

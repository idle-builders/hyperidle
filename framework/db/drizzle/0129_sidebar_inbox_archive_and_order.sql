-- Tasks gain `archived_at` so finished work stays visible until a person archives it.
-- Threads gain `position` so pinned conversations can be arranged in custom order.

ALTER TABLE "tasks" ADD COLUMN "archived_at" text;
--> statement-breakpoint

ALTER TABLE "threads" ADD COLUMN "position" integer NOT NULL DEFAULT 0;

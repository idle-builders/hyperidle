-- Server-side session mirror. The runner reports each session via edit_session;
-- the team sees handover notes and agent working status from here.
-- Owned by @hyperidle/session.

CREATE TABLE "agent_sessions" (
	"id" text PRIMARY KEY NOT NULL,
	"agent_id" text NOT NULL,
	"task_id" text,
	"thread_id" text,
	"state" text NOT NULL,
	"outcome" text,
	"attempt" integer DEFAULT 1 NOT NULL,
	"failure_reason" text,
	"handover_notes" text,
	"queued_at" text,
	"started_at" text,
	"ended_at" text,
	CONSTRAINT "agent_sessions_state_ck" CHECK ("state" IN ('queued','running','ended')),
	CONSTRAINT "agent_sessions_outcome_ck" CHECK ("outcome" IS NULL OR "outcome" IN ('completed','failed','stopped','paused'))
);
--> statement-breakpoint

ALTER TABLE "agent_sessions" ADD CONSTRAINT "agent_sessions_agent_id_fk" FOREIGN KEY ("agent_id") REFERENCES "public"."users"("id") ON DELETE RESTRICT ON UPDATE NO ACTION;
--> statement-breakpoint

ALTER TABLE "agent_sessions" ADD CONSTRAINT "agent_sessions_task_id_fk" FOREIGN KEY ("task_id") REFERENCES "public"."tasks"("id") ON DELETE RESTRICT ON UPDATE NO ACTION;
--> statement-breakpoint

ALTER TABLE "agent_sessions" ADD CONSTRAINT "agent_sessions_thread_id_fk" FOREIGN KEY ("thread_id") REFERENCES "public"."threads"("id") ON DELETE RESTRICT ON UPDATE NO ACTION;
--> statement-breakpoint

CREATE INDEX "agent_sessions_agent_id_idx" ON "agent_sessions" ("agent_id");
--> statement-breakpoint

CREATE INDEX "agent_sessions_task_id_idx" ON "agent_sessions" ("task_id");
--> statement-breakpoint

CREATE INDEX "agent_sessions_thread_id_idx" ON "agent_sessions" ("thread_id");
--> statement-breakpoint

CREATE INDEX "agent_sessions_state_idx" ON "agent_sessions" ("state");

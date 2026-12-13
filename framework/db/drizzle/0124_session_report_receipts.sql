ALTER TABLE "agent_sessions" ADD COLUMN "received_report_ids" text[] NOT NULL DEFAULT '{}';

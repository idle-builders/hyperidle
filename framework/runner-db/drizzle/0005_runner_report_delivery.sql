ALTER TABLE "pending_session_reports"
	DROP CONSTRAINT "pending_session_reports_pkey",
	ADD COLUMN "sequence" serial PRIMARY KEY,
	ADD COLUMN "report_id" uuid NOT NULL DEFAULT gen_random_uuid();

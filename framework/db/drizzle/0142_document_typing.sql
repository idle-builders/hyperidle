-- The one burst of typing a document has open: what it said before, and when it began and last grew.
CREATE TABLE "document_typing" (
	"document_id" text PRIMARY KEY REFERENCES "documents"("id") ON DELETE CASCADE,
	"title_before" text NOT NULL,
	"body_before" text NOT NULL,
	"actor" text NOT NULL,
	"since" timestamp with time zone NOT NULL DEFAULT clock_timestamp(),
	"at" timestamp with time zone NOT NULL DEFAULT clock_timestamp()
);
--> statement-breakpoint
-- Typing keeps a receipt several times a second, and each one sweeps the old ones.
CREATE INDEX "write_receipts_at" ON "write_receipts" ("at");

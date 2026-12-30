-- A huddle's setup message on its way to the copy its receiver is at. A crash may lose it.
CREATE UNLOGGED TABLE "signals" (
	"id" bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
	"sender" text NOT NULL,
	"recipient" text NOT NULL,
	"huddle_id" text NOT NULL,
	"frame" text NOT NULL,
	"at" timestamp with time zone DEFAULT clock_timestamp() NOT NULL
);
--> statement-breakpoint
CREATE INDEX "signals_sender" ON "signals" ("sender", "id");

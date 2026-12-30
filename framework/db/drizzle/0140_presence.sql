CREATE TABLE "presence" (
	"copy" text NOT NULL,
	"user_id" text NOT NULL,
	"runner" boolean NOT NULL,
	"until" timestamp with time zone NOT NULL,
	PRIMARY KEY ("copy", "user_id")
);
--> statement-breakpoint
CREATE INDEX "presence_user" ON "presence" ("user_id");
--> statement-breakpoint
CREATE TABLE "huddle_presence" (
	"huddle_id" text NOT NULL,
	"user_id" text NOT NULL,
	"seen" timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
	PRIMARY KEY ("huddle_id", "user_id")
);
--> statement-breakpoint
INSERT INTO "huddle_presence" ("huddle_id", "user_id")
SELECT m.id, p ->> 'id'
FROM "messages" m,
	jsonb_array_elements(CASE WHEN pg_input_is_valid(m.payload, 'jsonb') THEN
		CASE WHEN m.payload::jsonb -> 'endedAt' = 'null' AND jsonb_typeof(m.payload::jsonb -> 'people') = 'array'
		THEN m.payload::jsonb -> 'people' END END) p
WHERE m.type = 'huddle' AND m.deleted_at IS NULL AND m.redacted_at IS NULL
	AND p -> 'leftAt' = 'null' AND jsonb_typeof(p -> 'id') = 'string'
	AND EXISTS (SELECT FROM "users" u WHERE u.id = p ->> 'id')
	AND octet_length(p ->> 'id') BETWEEN 1 AND 2600 - octet_length(m.id)
ON CONFLICT DO NOTHING;

-- Migration 0128: a task in review remembers the card it waits on.
ALTER TABLE "tasks" ADD COLUMN "review_message_id" text;
--> statement-breakpoint
-- A task already in review waits on its newest open card.
UPDATE "tasks" t
SET "review_message_id" = (
	SELECT m."id" FROM "messages" m
	WHERE m."type" = 'review'
		AND m."resolved_at" IS NULL
		AND m."deleted_at" IS NULL
		AND (m."payload"::jsonb ->> 'taskId') = t."id"
	ORDER BY m."created_at" DESC
	LIMIT 1
)
WHERE t."state" = 'review';

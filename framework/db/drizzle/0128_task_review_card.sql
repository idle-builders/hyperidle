-- Migration 0128: a task in review remembers the card it waits on.
ALTER TABLE "tasks" ADD COLUMN "review_message_id" text;

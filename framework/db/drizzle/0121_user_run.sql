-- Migration 0121: add run flag to users.
-- A run is a users row (kind 'ai') created for one session of an agent program.
-- Listings and pickers hide run rows; they show only on tasks and threads.

ALTER TABLE "users" ADD COLUMN "run" boolean NOT NULL DEFAULT false;

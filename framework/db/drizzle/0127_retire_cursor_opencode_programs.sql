-- Only the claude and codex programs exist. A run row started from the
-- opencode or cursor program names a program the runner cannot start, so it
-- moves to codex — the same home agents on a retired harness move to in the
-- runner database.
UPDATE "users"
SET "program" = 'codex'
WHERE "program" IN ('opencode', 'cursor');

-- @lore: program — the AI program a run row was started from (e.g. "claude", "codex"); null for named agents, only set on run rows.
ALTER TABLE "users" ADD COLUMN "program" text;

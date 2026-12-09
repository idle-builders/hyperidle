-- One live session per agent per working folder replaces the per-agent session cap.
ALTER TABLE "agent_run_config" DROP COLUMN "max_concurrent_sessions";

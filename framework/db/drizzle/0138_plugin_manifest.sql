-- What an install keeps of the plugin's files, as JSON text: it may hold a NUL, which jsonb
-- refuses. The migrating program fills both from install_path right after this.
ALTER TABLE "plugins" ADD COLUMN "manifest" text;--> statement-breakpoint
ALTER TABLE "plugins" ADD COLUMN "mcp_servers" text;

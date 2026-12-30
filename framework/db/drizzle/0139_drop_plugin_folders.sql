ALTER TABLE "plugins" DROP COLUMN "install_path";--> statement-breakpoint
-- A kept answer about a plugin names the folder, so a repeated write is made again.
DELETE FROM "write_receipts" WHERE "reply" LIKE '%"contributions":%';

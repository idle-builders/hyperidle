ALTER TABLE "plugins" DROP COLUMN "install_path";--> statement-breakpoint
-- A retry must replay the saved view even if the install source is gone.
UPDATE write_receipts r SET reply = (
    SELECT json_object_agg(
        CASE WHEN key = 'path' THEN 'mcp' ELSE key END,
        CASE WHEN key = 'path' THEN to_json(p.mcp_servers) ELSE value END
    )::text
    FROM json_each(r.reply::json)
) FROM plugins p
WHERE r.reply::json->'contributions' IS NOT NULL
  AND r.reply::json->'path' IS NOT NULL
  AND (r.reply::json->'id')::text = to_json(p.id)::text;

-- Retire role-personas: mark all its installs removed, retire their agents,
-- archive their agent_file documents, and delete the contribution rows.
-- Fresh installs get discipline-skills instead (skills only, no agents).

-- Mark all role-personas plugin installs as removed.
UPDATE "plugins"
SET "state" = 'removed',
    "removed_at" = CURRENT_TIMESTAMP::text,
    "updated_at" = CURRENT_TIMESTAMP::text
WHERE "name" = 'role-personas' AND "state" <> 'removed';
--> statement-breakpoint

-- Retire agents contributed by role-personas plugins.
UPDATE "users"
SET "status" = 'retired'
WHERE "id" IN (
  SELECT pc."entity_id"
  FROM "plugin_contributions" pc
  INNER JOIN "plugins" p ON p."id" = pc."plugin_id"
  WHERE p."name" = 'role-personas'
    AND pc."kind" = 'agent'
);
--> statement-breakpoint

-- Archive documents contributed by role-personas plugins.
UPDATE "documents"
SET "status" = 'archived'
WHERE "id" IN (
  SELECT pc."entity_id"
  FROM "plugin_contributions" pc
  INNER JOIN "plugins" p ON p."id" = pc."plugin_id"
  WHERE p."name" = 'role-personas'
    AND pc."kind" = 'document'
);
--> statement-breakpoint

-- Remove all contribution rows for role-personas plugins.
DELETE FROM "plugin_contributions"
WHERE "plugin_id" IN (
  SELECT "id" FROM "plugins" WHERE "name" = 'role-personas'
);

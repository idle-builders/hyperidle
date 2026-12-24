ALTER TABLE users ADD COLUMN runner_device_hash text;
-- Existing shared keys predate device ownership. Let signed-in runners reclaim them.
UPDATE users SET key_hash = NULL
WHERE kind = 'ai' AND role <> 'system' AND key_hash IS NOT NULL
AND EXISTS (SELECT FROM users WHERE kind='human' AND email IS NOT NULL);

CREATE TABLE device_sessions (
    key_hash text PRIMARY KEY,
    user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE
);

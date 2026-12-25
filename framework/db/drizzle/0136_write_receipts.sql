CREATE TABLE write_receipts (
    user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key uuid NOT NULL,
    request bytea NOT NULL,
    reply text NOT NULL,
    at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, key)
);

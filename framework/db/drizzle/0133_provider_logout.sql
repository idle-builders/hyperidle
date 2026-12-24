-- Old sessions have no verified provider identity. Require a fresh shared sign-in.
DELETE FROM device_sessions;
ALTER TABLE device_sessions ADD COLUMN issuer text NOT NULL,
    ADD COLUMN subject text NOT NULL, ADD COLUMN sid text, ADD COLUMN issued bigint NOT NULL;
CREATE TABLE provider_logouts (
    issuer text NOT NULL, subject text, sid text, issued bigint NOT NULL,
    CHECK (subject IS NOT NULL OR sid IS NOT NULL),
    UNIQUE NULLS NOT DISTINCT (issuer, subject, sid)
);

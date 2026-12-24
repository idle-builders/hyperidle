-- An email-only account cannot be safely assigned to a provider subject.
DO $$
BEGIN
    IF EXISTS (SELECT FROM users WHERE email IS NOT NULL) THEN
        RAISE EXCEPTION 'Start this pre-alpha shared workspace with a fresh schema';
    END IF;
END $$;
ALTER TABLE users DROP COLUMN email,
    ADD COLUMN oidc_issuer text,
    ADD COLUMN oidc_subject text,
    ADD CONSTRAINT provider_identity_pair CHECK (
        (oidc_issuer IS NULL AND oidc_subject IS NULL) OR
        (kind='human' AND oidc_issuer IS NOT NULL AND oidc_subject IS NOT NULL
            AND oidc_issuer ~ '[^[:space:]]' AND oidc_subject ~ '[^[:space:]]')
    ),
    ADD UNIQUE (oidc_issuer, oidc_subject);

-- The account mirror and database backups both carry the credentials. Keep
-- the authenticator encrypted and only the digests of unused recovery codes.
ALTER TABLE ferrex.user_credentials
    ADD COLUMN totp_secret bytea,
    ADD COLUMN totp_last_step bigint,
    ADD COLUMN recovery_hashes text[] NOT NULL DEFAULT '{}',
    ADD COLUMN oidc_issuer text COLLATE "C",
    ADD COLUMN oidc_subject text COLLATE "C",
    ADD COLUMN oidc_link uuid,
    ADD CONSTRAINT authenticator_complete CHECK (
        (totp_secret IS NULL AND totp_last_step IS NULL AND cardinality(recovery_hashes) = 0) OR
        (totp_secret IS NOT NULL AND totp_last_step IS NOT NULL AND totp_last_step >= 0)
    ),
    ADD CONSTRAINT oidc_complete CHECK (
        (oidc_issuer IS NULL AND oidc_subject IS NULL AND oidc_link IS NULL) OR
        (oidc_issuer IS NOT NULL AND octet_length(oidc_issuer) BETWEEN 1 AND 1024
         AND oidc_subject IS NOT NULL AND octet_length(oidc_subject) BETWEEN 1 AND 255
         AND oidc_link IS NOT NULL)
    ),
    ADD CONSTRAINT oidc_identity UNIQUE (oidc_issuer, oidc_subject);

-- A listening import can be retried without incrementing counts twice.
-- Keep an undo delta only for the latest applied batch in a library.
CREATE TABLE ferrex.catalog_listening_transfers (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    snapshot uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    summary jsonb NOT NULL,
    input_hash bytea NOT NULL,
    undo jsonb,
    reversed_at timestamptz,
    PRIMARY KEY(account_id,library_id,snapshot)
);
CREATE UNIQUE INDEX catalog_listening_latest
    ON ferrex.catalog_listening_transfers(account_id,library_id) WHERE undo IS NOT NULL;

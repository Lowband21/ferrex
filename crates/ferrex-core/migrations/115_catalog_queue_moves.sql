-- A transfer continues one listening session across two physical leases.
-- Revoke the old lease, retain the prior timing and reject a stale writer.
ALTER TABLE ferrex.catalog_leases
    ADD COLUMN continued_session uuid,
    ADD COLUMN played_before_ms bigint NOT NULL DEFAULT 0 CHECK (played_before_ms >= 0);

CREATE TABLE ferrex.catalog_queue_moves (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    queue_id uuid NOT NULL,
    sequence bigint NOT NULL,
    successor uuid NOT NULL,
    target_lease uuid NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(account_id,library_id,queue_id),
    UNIQUE(account_id,target_lease)
);
CREATE INDEX catalog_moves_expiry ON ferrex.catalog_queue_moves(account_id,expires_at);

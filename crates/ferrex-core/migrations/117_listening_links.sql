-- Listening history stays local unless a full login has enabled exactly
-- this destination for this library. Keep provider credentials out of SQL.
CREATE TABLE ferrex.catalog_listening_links (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    destination bytea NOT NULL CHECK (octet_length(destination)=32),
    enabled_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(account_id,library_id)
);

-- Write ownership is claimed before sending. A lost response never silently
-- resends a listen. When a link is removed, discard any unsent work with it.
CREATE TABLE ferrex.catalog_listen_deliveries (
    account_id uuid NOT NULL,
    library_id uuid NOT NULL,
    session_id uuid NOT NULL,
    state text NOT NULL CHECK (state IN ('ready','sending','sent','unknown','rejected','missing')),
    changed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    next_try timestamptz,
    PRIMARY KEY(account_id,session_id),
    FOREIGN KEY(account_id,session_id) REFERENCES ferrex.catalog_history(account_id,session_id) ON DELETE CASCADE,
    FOREIGN KEY(account_id,library_id) REFERENCES ferrex.catalog_listening_links(account_id,library_id) ON DELETE CASCADE
);
CREATE INDEX catalog_listens_by_link ON ferrex.catalog_listen_deliveries(account_id,library_id,state,changed_at);

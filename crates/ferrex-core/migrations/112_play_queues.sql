-- Playback snapshots belong to an account. A reference confers no
-- permission. Each re-open resolves fresh summaries and a new lease.
CREATE TABLE ferrex.catalog_play_queues (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    sequence bigint NOT NULL CHECK (sequence > 0),
    content uuid NOT NULL,
    lease_id uuid NOT NULL,
    active_item uuid NOT NULL,
    manifest_revision bigint NOT NULL,
    items uuid[] NOT NULL CHECK (cardinality(items) BETWEEN 1 AND 32768),
    original integer[] NOT NULL,
    cursor_index integer NOT NULL CHECK (cursor_index BETWEEN 0 AND cardinality(items)-1),
    repeat_mode text NOT NULL CHECK (repeat_mode IN ('off','all','one')),
    position_ms bigint CHECK (position_ms>=0),
    finished boolean NOT NULL DEFAULT false,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (account_id,library_id,id),
    UNIQUE (account_id,lease_id),
    CHECK (active_item=items[cursor_index+1]),
    CHECK (cardinality(original)=0 OR cardinality(original)=cardinality(items))
);
CREATE INDEX catalog_queues_recent ON ferrex.catalog_play_queues(account_id,library_id,updated_at DESC,id);

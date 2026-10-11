-- Every operation writer updates this row before reading outcomes. Under RR a
-- waiter with a pre-commit snapshot must restart instead of missing an outcome.
CREATE TABLE collection_authoring_owner_fences (
    owner_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    fence uuid NOT NULL
);
-- Failure records are created only by explicit resolution, never ordinary retry.
-- Like success receipts they survive collection deletion and are not expired.
CREATE TABLE collection_authoring_rejections (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    server_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    payload_hash text NOT NULL,
    reason text NOT NULL CHECK (reason IN (
        'collection_query_source_changed', 'collection_revision_changed',
        'collection_edit_observation_changed', 'collection_edit_version_changed'
    )),
    authority jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, server_id, operation_id)
);

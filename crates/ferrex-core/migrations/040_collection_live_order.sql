-- Saved order is an overlay of the existing live owner, not a second membership.
-- Each accepted explicit order is immutable and tied to its overlay revision.
-- The existing head/publication records the current surviving order on refresh.
CREATE TABLE live_collection_order_versions (
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    overlay_revision bigint NOT NULL,
    ordered_members jsonb NOT NULL CHECK (jsonb_typeof(ordered_members)='array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(collection_id,overlay_revision)
);

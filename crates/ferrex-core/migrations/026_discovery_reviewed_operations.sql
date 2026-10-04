-- A refinement is a new immutable proposal, with its original command and rule
-- reserved in the same transaction as the inference run.
ALTER TABLE semantic_discovery_runs ADD COLUMN refinement jsonb;
ALTER TABLE semantic_discovery_runs ADD CONSTRAINT discovery_refinement_object
    CHECK (refinement IS NULL OR jsonb_typeof(refinement) = 'object');

CREATE TABLE live_collection_creation_requests (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    payload_hash text NOT NULL,
    receipt jsonb NOT NULL CHECK (jsonb_typeof(receipt) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, request_id)
);
-- No collection FK: deleting the result must never permit replay to recreate it.

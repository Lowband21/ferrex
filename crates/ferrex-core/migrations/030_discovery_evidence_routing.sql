-- Additive: historical plans, evaluations, proposals and their digests are untouched.
CREATE TABLE ferrex.semantic_discovery_progress (
    proposal_id uuid PRIMARY KEY REFERENCES ferrex.semantic_discovery_runs(id) ON DELETE CASCADE,
    root_id uuid NOT NULL REFERENCES ferrex.semantic_discovery_runs(id) ON DELETE CASCADE,
    plan_revision text NOT NULL,
    state jsonb NOT NULL,
    CHECK (state->>'version' = '1')
);
CREATE INDEX semantic_discovery_progress_root ON ferrex.semantic_discovery_progress(root_id);

ALTER TABLE ferrex.semantic_discovery_evaluations DROP CONSTRAINT semantic_discovery_evaluations_version_check;
ALTER TABLE ferrex.semantic_discovery_evaluations ADD CHECK (version IN (1,2));

-- Shared retrieval is keyed by exact recipe + authorized target metadata; no
-- actor-name-only reuse. The reservation row survives empty/error outcomes.
CREATE TABLE ferrex.semantic_discovery_shared_sources (
    root_id uuid NOT NULL REFERENCES ferrex.semantic_discovery_runs(id) ON DELETE CASCADE,
    binding_hash text NOT NULL,
    owner_id uuid NOT NULL REFERENCES ferrex.semantic_discovery_runs(id),
    status text NOT NULL CHECK(status IN ('reserved','complete','unknown')),
    sources jsonb,
    PRIMARY KEY(root_id,binding_hash)
);

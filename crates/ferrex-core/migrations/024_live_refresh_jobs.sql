-- Link accepted-policy refresh to its durable inference result before execution.
-- Restart can adopt a completed proposal without sending another provider call.
CREATE TABLE live_collection_refresh_jobs (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    expected jsonb NOT NULL,
    proposal_id uuid NOT NULL REFERENCES semantic_discovery_runs(id),
    run_id uuid NOT NULL REFERENCES intelligence_runs(id),
    lease_id uuid,
    status text NOT NULL DEFAULT 'running' CHECK(status IN ('running','succeeded','failed')),
    error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    PRIMARY KEY(owner_id,request_id)
);
CREATE INDEX live_refresh_jobs_pending ON live_collection_refresh_jobs(created_at) WHERE status='running';

-- Explicit, server-grounded discovery with durable usage reservations.
CREATE TABLE semantic_discovery_budget (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    background_enabled boolean NOT NULL DEFAULT false,
    monthly_token_budget bigint NOT NULL DEFAULT 0 CHECK(monthly_token_budget >= 0),
    monthly_request_budget bigint NOT NULL DEFAULT 0 CHECK(monthly_request_budget >= 0),
    revision bigint NOT NULL DEFAULT 1,
    updated_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO semantic_discovery_budget(singleton) VALUES(true);
CREATE TABLE semantic_discovery_runs (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL UNIQUE REFERENCES intelligence_runs(id),
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    policy_revision bigint NOT NULL,
    corpus_revision bigint NOT NULL,
    request jsonb NOT NULL,
    status text NOT NULL CHECK(status IN ('queued','running','succeeded','failed','cancelled')),
    background boolean NOT NULL DEFAULT false,
    reserved_tokens bigint NOT NULL CHECK(reserved_tokens >= 0),
    accounted_tokens bigint NOT NULL DEFAULT 0 CHECK(accounted_tokens >= 0),
    usage_known boolean NOT NULL DEFAULT true,
    charged_requests integer NOT NULL DEFAULT 0,
    proposal jsonb,
    error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    UNIQUE(owner_id,request_id)
);
CREATE UNIQUE INDEX semantic_discovery_one_interactive_account ON semantic_discovery_runs(owner_id)
    WHERE NOT background AND status IN ('queued','running');
CREATE UNIQUE INDEX semantic_discovery_one_background_worker ON semantic_discovery_runs(background)
    WHERE background AND status IN ('queued','running');
CREATE INDEX semantic_discovery_account_created ON semantic_discovery_runs(owner_id,created_at DESC);

-- Server-owned evaluation snapshots are independent of selection context size.
CREATE TABLE semantic_discovery_evaluations (
    proposal_id uuid PRIMARY KEY REFERENCES semantic_discovery_runs(id) ON DELETE CASCADE,
    version integer NOT NULL CHECK(version = 1),
    query_plan jsonb NOT NULL,
    query_plan_revision text NOT NULL,
    revision text,
    finalized boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    finalized_at timestamptz
);
CREATE TABLE semantic_discovery_evaluated_candidates (
    proposal_id uuid NOT NULL REFERENCES semantic_discovery_evaluations(proposal_id) ON DELETE CASCADE,
    media_kind text NOT NULL CHECK(media_kind IN ('movie','series')),
    media_id uuid NOT NULL,
    evidence jsonb NOT NULL,
    evidence_hash text NOT NULL,
    judgment jsonb,
    judgment_history jsonb NOT NULL DEFAULT '[]'::jsonb,
    lexical_rank bigint NOT NULL DEFAULT 0,
    match_probability double precision CHECK(match_probability >= 0 AND match_probability <= 1),
    inspected boolean NOT NULL DEFAULT false,
    selected boolean NOT NULL DEFAULT false,
    uncertain boolean NOT NULL DEFAULT true,
    relevance_rank bigint,
    PRIMARY KEY(proposal_id,media_kind,media_id)
);
CREATE INDEX semantic_discovery_evaluated_relevance ON semantic_discovery_evaluated_candidates(proposal_id,relevance_rank,media_kind,media_id);
CREATE TABLE semantic_discovery_research_cache (
    media_kind text NOT NULL CHECK(media_kind IN ('movie','series')),
    media_id uuid NOT NULL,
    metadata_hash text NOT NULL,
    query_hash text NOT NULL,
    sources jsonb NOT NULL,
    retrieved_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(media_kind,media_id,metadata_hash,query_hash)
);

-- Serialize every candidate mutation against finalization, including a writer
-- that began before the finalizer acquired its lock.
CREATE FUNCTION guard_discovery_evaluation_candidate() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE snapshot_finalized boolean;
BEGIN
    SELECT finalized INTO snapshot_finalized FROM semantic_discovery_evaluations
    WHERE proposal_id=COALESCE(NEW.proposal_id,OLD.proposal_id) FOR SHARE;
    IF snapshot_finalized THEN RAISE EXCEPTION 'discovery evaluation snapshot is immutable'; END IF;
    RETURN COALESCE(NEW,OLD);
END $$;
CREATE TRIGGER discovery_evaluation_candidate_immutable BEFORE INSERT OR UPDATE OR DELETE
ON semantic_discovery_evaluated_candidates FOR EACH ROW EXECUTE FUNCTION guard_discovery_evaluation_candidate();

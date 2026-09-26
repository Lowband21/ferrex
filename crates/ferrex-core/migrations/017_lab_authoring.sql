-- Private, durable authoring evidence. No dependence on transcript retention or channels.
CREATE SCHEMA IF NOT EXISTS ferrex;

DO $$
DECLARE
    app_schema text;
BEGIN
    SELECT n.nspname
    INTO app_schema
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relname = 'libraries'
      AND c.relkind IN ('r', 'p')
      AND n.nspname IN ('ferrex', 'public')
    ORDER BY CASE WHEN n.nspname = 'ferrex' THEN 0 ELSE 1 END
    LIMIT 1;

    IF app_schema IS NULL THEN
        app_schema := 'ferrex';
    END IF;

    PERFORM set_config('search_path', format('%I, public', app_schema), false);
END $$;


CREATE TABLE lab_snapshots (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    library_id uuid REFERENCES libraries(id) ON DELETE SET NULL,
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 16777216),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id)
);
CREATE TABLE lab_recipe_heads (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id)
);
CREATE TABLE lab_recipe_versions (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    snapshot_id uuid NOT NULL,
    parent_id uuid,
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 1048576),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id, revision),
    FOREIGN KEY (owner_id, id) REFERENCES lab_recipe_heads(owner_id, id) ON DELETE CASCADE,
    FOREIGN KEY (owner_id, snapshot_id) REFERENCES lab_snapshots(owner_id, id),
    FOREIGN KEY (owner_id, parent_id) REFERENCES lab_recipe_heads(owner_id, id)
);
ALTER TABLE lab_recipe_heads ADD FOREIGN KEY (owner_id, id, revision)
    REFERENCES lab_recipe_versions(owner_id, id, revision) DEFERRABLE INITIALLY DEFERRED;
CREATE TABLE lab_candidates (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    snapshot_id uuid NOT NULL,
    recipe_id uuid NOT NULL,
    recipe_revision bigint NOT NULL,
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 16777216),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id),
    FOREIGN KEY (owner_id, snapshot_id) REFERENCES lab_snapshots(owner_id, id),
    FOREIGN KEY (owner_id, recipe_id, recipe_revision) REFERENCES lab_recipe_versions(owner_id, id, revision)
);
CREATE TABLE lab_proposals (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    recipe_id uuid NOT NULL,
    recipe_revision bigint NOT NULL,
    candidate_id uuid NOT NULL,
    parent_id uuid,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 1048576),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id),
    FOREIGN KEY (owner_id, recipe_id, recipe_revision) REFERENCES lab_recipe_versions(owner_id, id, revision),
    FOREIGN KEY (owner_id, candidate_id) REFERENCES lab_candidates(owner_id, id),
    FOREIGN KEY (owner_id, parent_id) REFERENCES lab_proposals(owner_id, id)
);
CREATE TABLE lab_feedback (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    proposal_id uuid NOT NULL,
    compared_proposal_id uuid,
    supersedes_id uuid,
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 1048576),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, id),
    FOREIGN KEY (owner_id, proposal_id) REFERENCES lab_proposals(owner_id, id),
    FOREIGN KEY (owner_id, compared_proposal_id) REFERENCES lab_proposals(owner_id, id),
    FOREIGN KEY (owner_id, supersedes_id) REFERENCES lab_feedback(owner_id, id)
);
CREATE INDEX lab_snapshot_listing ON lab_snapshots(owner_id, created_at DESC, id);
CREATE INDEX lab_recipe_listing ON lab_recipe_heads(owner_id, updated_at DESC, id);
CREATE INDEX lab_proposal_listing ON lab_proposals(owner_id, created_at DESC, id);
CREATE INDEX lab_proposal_recipe ON lab_proposals(owner_id, recipe_id, recipe_revision);
CREATE INDEX lab_proposal_parent ON lab_proposals(owner_id, parent_id);
CREATE INDEX lab_proposal_status ON lab_proposals(owner_id, status);
CREATE INDEX lab_feedback_listing ON lab_feedback(owner_id, proposal_id, created_at, id);

CREATE FUNCTION lab_reject_evidence_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Lab evidence is immutable' USING ERRCODE = '23514';
END $$;
-- Library deletion revokes future adoption without erasing private historical evidence.
CREATE FUNCTION lab_check_snapshot_detachment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.library_id IS NOT NULL AND NEW.library_id IS NULL
       AND (NEW.owner_id, NEW.id, NEW.payload, NEW.created_at)
           IS NOT DISTINCT FROM (OLD.owner_id, OLD.id, OLD.payload, OLD.created_at) THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'Lab snapshot evidence is immutable' USING ERRCODE = '23514';
END $$;
CREATE TRIGGER lab_snapshot_immutable BEFORE UPDATE ON lab_snapshots
    FOR EACH ROW EXECUTE FUNCTION lab_check_snapshot_detachment();
CREATE TRIGGER lab_recipe_version_immutable BEFORE UPDATE ON lab_recipe_versions
    FOR EACH ROW EXECUTE FUNCTION lab_reject_evidence_update();
CREATE TRIGGER lab_candidate_immutable BEFORE UPDATE ON lab_candidates
    FOR EACH ROW EXECUTE FUNCTION lab_reject_evidence_update();
CREATE TRIGGER lab_feedback_immutable BEFORE UPDATE ON lab_feedback
    FOR EACH ROW EXECUTE FUNCTION lab_reject_evidence_update();
CREATE FUNCTION lab_check_proposal_transition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status NOT IN ('queued', 'running') OR NEW.status = 'queued'
       OR (OLD.status = 'running' AND NEW.status = 'running')
       OR (NEW.owner_id, NEW.id, NEW.recipe_id, NEW.recipe_revision, NEW.candidate_id, NEW.parent_id, NEW.created_at)
          IS DISTINCT FROM (OLD.owner_id, OLD.id, OLD.recipe_id, OLD.recipe_revision, OLD.candidate_id, OLD.parent_id, OLD.created_at) THEN
        RAISE EXCEPTION 'Invalid Lab proposal transition' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER lab_proposal_terminal BEFORE UPDATE ON lab_proposals
    FOR EACH ROW EXECUTE FUNCTION lab_check_proposal_transition();

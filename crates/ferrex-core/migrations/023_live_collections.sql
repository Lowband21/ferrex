-- Independent policy, overlay and generated membership revisions. Existing
-- collection rows remain the public identity and current browse projection.
CREATE TABLE live_collection_heads (
    collection_id uuid PRIMARY KEY REFERENCES collection_definitions(id) ON DELETE CASCADE,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    policy_revision bigint NOT NULL CHECK (policy_revision > 0),
    membership_revision bigint NOT NULL DEFAULT 0 CHECK (membership_revision >= 0),
    overlay_revision bigint NOT NULL DEFAULT 0 CHECK (overlay_revision >= 0),
    policy jsonb NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    pinned jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(pinned) = 'array'),
    excluded jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(excluded) = 'array'),
    members jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(members) = 'array'),
    generated_members jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(generated_members) = 'array'),
    next_refresh_at timestamptz NOT NULL DEFAULT now(),
    lease_id uuid,
    lease_until timestamptz,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX live_collections_due ON live_collection_heads (next_refresh_at)
    WHERE (policy->>'automatic')::boolean = true;

CREATE TABLE live_collection_policy_versions (
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    revision bigint NOT NULL,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    policy jsonb NOT NULL,
    accepted_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (collection_id, revision)
);
CREATE TABLE live_collection_membership_versions (
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    revision bigint NOT NULL,
    policy_revision bigint NOT NULL,
    overlay_revision bigint NOT NULL,
    access_revision bigint NOT NULL,
    corpus_revision bigint NOT NULL,
    members jsonb NOT NULL,
    source_proposal_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (collection_id, revision)
);
CREATE TABLE live_collection_overlay_versions (
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    revision bigint NOT NULL,
    pinned jsonb NOT NULL,
    excluded jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (collection_id, revision)
);
CREATE TABLE live_refresh_dispatch (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    nonce bigint NOT NULL DEFAULT 0
);
INSERT INTO live_refresh_dispatch(singleton) VALUES(true);
-- Operation identity remains owner-scoped; payload mismatch is a conflict.
CREATE TABLE live_collection_receipts (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    collection_id uuid NOT NULL REFERENCES collection_definitions(id) ON DELETE CASCADE,
    payload_hash text NOT NULL,
    receipt jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, request_id)
);

-- Legacy manual editors cannot bypass overlays after a collection becomes live.
-- Lock the same collection row used by policy acceptance before inspecting head.
CREATE FUNCTION guard_live_collection_projection() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE target uuid; head_revision bigint;
BEGIN
    target := CASE WHEN TG_OP='DELETE' THEN OLD.collection_id ELSE NEW.collection_id END;
    PERFORM 1 FROM collection_definitions WHERE id=target FOR UPDATE;
    SELECT membership_revision INTO head_revision FROM live_collection_heads WHERE collection_id=target;
    IF head_revision IS NOT NULL AND current_setting('ferrex.live_membership_writer',true)
        IS DISTINCT FROM (target::text||':'||head_revision::text) THEN
        RAISE EXCEPTION 'Live collection membership requires a pin/exclusion or accepted refresh' USING ERRCODE='40001';
    END IF;
    RETURN CASE WHEN TG_OP='DELETE' THEN OLD ELSE NEW END;
END;
$$;
CREATE TRIGGER live_collection_projection_guard BEFORE INSERT OR UPDATE OR DELETE
    ON collection_manual_memberships FOR EACH ROW EXECUTE FUNCTION guard_live_collection_projection();

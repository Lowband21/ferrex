-- Connected status/explicit selection only. No channel/watch ownership change.
-- Root reservation: connected-playback-wave002. Earlier migrations are immutable.
SET search_path TO ferrex, public;
CREATE TABLE companion_connected_states (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    incarnation uuid NOT NULL REFERENCES companion_receivers(incarnation) ON DELETE CASCADE,
    sequence bigint NOT NULL CHECK(sequence>0),
    snapshot jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,incarnation),
    CHECK(jsonb_typeof(snapshot)='object')
);
CREATE TABLE companion_connected_grants (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    selection_grant_id uuid NOT NULL REFERENCES companion_grants(id) ON DELETE CASCADE,
    controller_session_id uuid NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    revision bigint NOT NULL DEFAULT 1 CHECK(revision>0),
    expires_at timestamptz NOT NULL,
    revoked boolean NOT NULL DEFAULT false,
    PRIMARY KEY(owner_id,id)
);
CREATE INDEX companion_connected_grant_expiry ON companion_connected_grants(owner_id,expires_at);

-- Connected status, explicit selection and bounded ordinary command receipts.
-- Channel/watch transaction ownership and existing progress policies stay unchanged.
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

-- Commands and execution receipts are facts; only authorize POST issues a permit.
CREATE TABLE companion_connected_operations (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    controller_session_id uuid NOT NULL,
    receiver_session_id uuid NOT NULL,
    incarnation uuid NOT NULL,
    grant_id uuid NOT NULL,
    request jsonb NOT NULL,
    digest text NOT NULL CHECK(length(digest)=64),
    document jsonb NOT NULL,
    execution text NOT NULL CHECK(execution IN ('pending','authorized','observed','failed_before_effect','unknown','cancelled','superseded','expired')),
    delivered boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL,
    retained_until timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,id)
);
CREATE INDEX companion_connected_operation_retention ON companion_connected_operations(owner_id,retained_until);
CREATE INDEX companion_connected_operation_receiver ON companion_connected_operations(owner_id,incarnation);
-- Unknown execution blocks conflicting remote commands until explicit recovery.
CREATE UNIQUE INDEX companion_connected_operation_active ON companion_connected_operations(owner_id,incarnation)
    WHERE execution IN ('pending','authorized','unknown');
CREATE TABLE companion_connected_sequences (
    owner_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    sequence bigint NOT NULL DEFAULT 0 CHECK(sequence>=0)
);
CREATE TABLE companion_connected_events (
    owner_id uuid NOT NULL,
    sequence bigint NOT NULL CHECK(sequence>0),
    incarnation uuid NOT NULL,
    operation_id uuid NOT NULL,
    PRIMARY KEY(owner_id,sequence),
    FOREIGN KEY(owner_id,operation_id) REFERENCES companion_connected_operations(owner_id,id) ON DELETE CASCADE
);
CREATE INDEX companion_connected_event_receiver ON companion_connected_events(owner_id,incarnation,sequence);

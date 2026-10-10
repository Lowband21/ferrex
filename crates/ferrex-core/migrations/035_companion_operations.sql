-- C2a does not enable a native adapter, change playback ownership or add queues.
SET search_path TO ferrex, public;
ALTER TABLE companion_receivers ADD COLUMN protocol_version smallint NOT NULL DEFAULT 1 CHECK (protocol_version IN (1,2));
ALTER TABLE companion_receivers ADD COLUMN control_epoch bigint NOT NULL DEFAULT 0 CHECK(control_epoch>=0);
ALTER TABLE companion_receivers ADD COLUMN local_sequence bigint NOT NULL DEFAULT 0 CHECK(local_sequence>=0);
ALTER TABLE companion_grants ADD COLUMN scope text NOT NULL DEFAULT 'read_target' CHECK(scope IN ('read_target','pause'));
CREATE TABLE companion_operations (
 id uuid NOT NULL,
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 controller_session_id uuid NOT NULL,
 receiver_session_id uuid NOT NULL,
 incarnation uuid NOT NULL,
 grant_id uuid NOT NULL,
 request jsonb NOT NULL,
 digest text NOT NULL,
 created_at timestamptz NOT NULL,
 expires_at timestamptz NOT NULL,
 retained_until timestamptz NOT NULL,
 receipt jsonb NOT NULL,
 authorization_record jsonb,
 observed_report jsonb,
 updated_at timestamptz NOT NULL DEFAULT now(),
 PRIMARY KEY(owner_id,id),
 CHECK(expires_at>created_at)
);
CREATE INDEX companion_operation_owner ON companion_operations(owner_id,retained_until);
CREATE INDEX companion_operation_receiver ON companion_operations(owner_id,incarnation,created_at,id);

CREATE TABLE companion_operation_sequences (
 owner_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
 sequence bigint NOT NULL DEFAULT 0
);
CREATE TABLE companion_operation_events (
 owner_id uuid NOT NULL,
 sequence bigint NOT NULL,
 incarnation uuid NOT NULL,
 operation_id uuid NOT NULL,
 PRIMARY KEY(owner_id,sequence),
 FOREIGN KEY(owner_id,operation_id) REFERENCES companion_operations(owner_id,id) ON DELETE CASCADE
);

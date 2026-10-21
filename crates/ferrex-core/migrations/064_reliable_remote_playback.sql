-- Additive reliable transfer/session facts. No activation or history rewrite.
SET search_path TO ferrex, public;
CREATE TABLE companion_playback_sessions (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 id uuid NOT NULL,
 identity_key text NOT NULL,
 owner_client_device_id uuid NOT NULL,
 owner_incarnation uuid NOT NULL,
 ownership_revision bigint NOT NULL CHECK(ownership_revision>0),
 context jsonb NOT NULL,
 queue_revision bigint NOT NULL CHECK(queue_revision>0),
 updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,id),
 UNIQUE(owner_id,identity_key)
);
CREATE INDEX companion_playback_session_receiver ON companion_playback_sessions(owner_id,owner_incarnation);
CREATE TABLE companion_receiver_executors (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 incarnation uuid NOT NULL REFERENCES companion_receivers(incarnation) ON DELETE CASCADE,
 executor_instance_id uuid NOT NULL,
 registration jsonb NOT NULL,
 PRIMARY KEY(owner_id,incarnation),
 UNIQUE(owner_id,executor_instance_id)
);
CREATE TABLE companion_executor_closures (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 previous_incarnation uuid NOT NULL,
 current_incarnation uuid NOT NULL,
 client_device_id uuid NOT NULL,
 device_session_id uuid NOT NULL,
 request jsonb NOT NULL,
 facts jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,previous_incarnation)
);
ALTER TABLE companion_playback_sessions ADD COLUMN parked_queue jsonb;
ALTER TABLE companion_playback_sessions ADD COLUMN parked_continuation jsonb;
-- A compensation is a linked new execution identity, never another use of an
-- old transfer permit. It shares the existing active-per-incarnation constraint.
ALTER TABLE companion_connected_operations DROP CONSTRAINT companion_connected_operations_kind_check;
ALTER TABLE companion_connected_operations ADD CONSTRAINT companion_connected_operations_kind_check CHECK(kind IN ('command','queue_boundary','transfer','transfer_compensation'));
ALTER TABLE companion_connected_operations DROP CONSTRAINT connected_operation_authority_kind;
ALTER TABLE companion_connected_operations ADD CONSTRAINT connected_operation_authority_kind CHECK((kind='queue_boundary' AND grant_id IS NULL) OR (kind IN ('command','transfer','transfer_compensation') AND grant_id IS NOT NULL));
CREATE TABLE companion_active_sessions (
 owner_id uuid NOT NULL,
 incarnation uuid NOT NULL,
 session_id uuid NOT NULL,
 PRIMARY KEY(owner_id,incarnation),
 UNIQUE(owner_id,session_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES companion_playback_sessions(owner_id,id) ON DELETE CASCADE
);
CREATE TABLE companion_native_closures (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 incarnation uuid NOT NULL,
 control_epoch bigint NOT NULL CHECK(control_epoch>=0),
 local_generation bigint NOT NULL CHECK(local_generation>0),
 request jsonb NOT NULL,
 authority jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,incarnation,control_epoch,local_generation)
);
-- Persist the existing WS run locator so a long control outage/server restart
-- can reconnect the same executor without claiming predecessor termination.
ALTER TABLE companion_receiver_executors ADD COLUMN live_run_id uuid;
CREATE TABLE companion_separate_starts (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 operation_id uuid NOT NULL,
 blocker_operation_id uuid NOT NULL,
 previous_incarnation uuid NOT NULL,
 request jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,operation_id)
);
CREATE INDEX companion_separate_start_blocker ON companion_separate_starts(owner_id,blocker_operation_id);
CREATE TABLE companion_closure_attempts (
 owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 request_id uuid NOT NULL,
 previous_incarnation uuid NOT NULL,
 endpoint_incarnation uuid NOT NULL,
 fenced_by_incarnation uuid NOT NULL,
 client_device_id uuid NOT NULL,
 device_session_id uuid NOT NULL,
 request jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,request_id)
);
CREATE INDEX companion_closure_attempt_previous ON companion_closure_attempts(owner_id,previous_incarnation);

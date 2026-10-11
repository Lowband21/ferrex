-- T1 requests contain no access/refresh token values or plaintext poll secrets.
SET search_path TO ferrex,public;
CREATE TABLE tv_authorization_requests (
 id uuid PRIMARY KEY, create_id uuid NOT NULL UNIQUE, server_id uuid NOT NULL,
 device jsonb NOT NULL, fingerprint text NOT NULL, request_digest text NOT NULL,
 poll_hash text NOT NULL, code_nonce bytea NOT NULL, code_hash text NOT NULL UNIQUE,
 state text NOT NULL CHECK(state IN ('pending','approved','issued','denied','cancelled','expired','authority_unavailable','abandoned')),
 revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
 created_at timestamptz NOT NULL, expires_at timestamptz NOT NULL, retained_until timestamptz NOT NULL,
 owner_id uuid, approver_session_id uuid, approver_expires_at timestamptz,
 decision_id uuid, decision_digest text,
 redeem_id uuid, redeem_digest text, issued_session_id uuid, issued_device_id uuid, issued_family_id uuid,
 recovery_until timestamptz, terminal_id uuid, terminal_digest text, next_poll_at timestamptz NOT NULL,
 CHECK(expires_at>created_at)
);
CREATE INDEX tv_authorization_retention ON tv_authorization_requests(retained_until);
CREATE INDEX tv_authorization_owner ON tv_authorization_requests(owner_id);
CREATE TABLE tv_authorization_reviews (
 handle_hash text PRIMARY KEY, request_id uuid NOT NULL REFERENCES tv_authorization_requests(id) ON DELETE CASCADE,
 owner_id uuid NOT NULL, session_id uuid NOT NULL, revision bigint NOT NULL, expires_at timestamptz NOT NULL
);
CREATE TABLE tv_authorization_limits (key text PRIMARY KEY, hits bigint NOT NULL, expires_at timestamptz NOT NULL);
CREATE TABLE tv_authorization_capacity (singleton boolean PRIMARY KEY CHECK(singleton));
INSERT INTO tv_authorization_capacity VALUES(true);

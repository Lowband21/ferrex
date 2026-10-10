-- Dedicated presence and read-only selection authority; no playback ownership.
SET search_path TO ferrex, public;
CREATE TABLE companion_receivers (
    incarnation uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_session_id uuid NOT NULL REFERENCES auth_device_sessions(id) ON DELETE CASCADE,
    auth_session_id uuid NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    client_device_id uuid NOT NULL,
    device_name text NOT NULL CHECK (char_length(device_name) <= 128),
    platform text NOT NULL CHECK (platform IN ('iced','android_tv','android_phone')),
    sequence bigint NOT NULL DEFAULT 0 CHECK (sequence >= 0),
    expires_at timestamptz NOT NULL,
    withdrawn boolean NOT NULL DEFAULT false,
    is_current boolean NOT NULL DEFAULT true
);
CREATE UNIQUE INDEX companion_receiver_current_device ON companion_receivers(owner_id, device_session_id) WHERE is_current;
CREATE INDEX companion_receiver_owner_expiry ON companion_receivers(owner_id, expires_at);
CREATE TABLE companion_grants (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    controller_session_id uuid NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    controller_device_session_id uuid NOT NULL REFERENCES auth_device_sessions(id) ON DELETE CASCADE,
    controller_client_device_id uuid NOT NULL,
    target_incarnation uuid NOT NULL REFERENCES companion_receivers(incarnation) ON DELETE CASCADE,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    expires_at timestamptz NOT NULL,
    revoked boolean NOT NULL DEFAULT false
);
CREATE INDEX companion_grant_owner_expiry ON companion_grants(owner_id, expires_at);
CREATE TABLE companion_receipts (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    auth_session_id uuid NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    response jsonb NOT NULL,
    retained_until timestamptz NOT NULL,
    PRIMARY KEY(owner_id, auth_session_id, request_id)
);
CREATE INDEX companion_receipt_cleanup ON companion_receipts(owner_id, retained_until);

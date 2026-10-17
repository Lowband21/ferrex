-- Separate purpose/session-bound enrollment challenges cannot be consumed by
-- the legacy PIN login/set endpoints. No PIN/password/proof is retained.
CREATE TABLE auth_device_enrollments (
    id uuid PRIMARY KEY,
    server_id uuid NOT NULL,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    session_id uuid NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    device_id uuid NOT NULL REFERENCES auth_device_sessions(id) ON DELETE CASCADE,
    public_key text NOT NULL,
    purpose text NOT NULL CHECK (purpose IN ('verify_existing','create_if_absent')),
    nonce bytea NOT NULL,
    pin_version timestamptz,
    pin_salt bytea NOT NULL,
    state text NOT NULL CHECK (state IN ('pending','succeeded','pin_invalid','locked','pin_state_changed','expired','proof_invalid')),
    expires_at timestamptz NOT NULL,
    retained_until timestamptz NOT NULL
);
CREATE INDEX auth_device_enrollments_owner ON auth_device_enrollments(user_id, retained_until);

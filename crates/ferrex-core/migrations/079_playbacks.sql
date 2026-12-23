-- How each film that was started lately is played. A converted stream carries
-- on from here after the server restarts. Rows go away a day after their last
-- use.
CREATE TABLE ferrex.playbacks (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    device_session_id uuid
        REFERENCES ferrex.auth_device_sessions(id) ON DELETE SET NULL,
    media_file_id uuid NOT NULL
        REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    -- What the app can play and what its viewer chose.
    request jsonb NOT NULL,
    -- What it was given, and why.
    plan jsonb NOT NULL,
    -- What a converted stream needs to go on. NULL for the original.
    stream jsonb,
    opened_at timestamp with time zone NOT NULL DEFAULT now(),
    used_at timestamp with time zone NOT NULL DEFAULT now()
);

CREATE INDEX playbacks_user_idx ON ferrex.playbacks (user_id);
CREATE INDEX playbacks_device_idx ON ferrex.playbacks (device_session_id);
CREATE INDEX playbacks_media_file_idx ON ferrex.playbacks (media_file_id);
CREATE INDEX playbacks_used_idx ON ferrex.playbacks (used_at);

ALTER TABLE ferrex.auth_device_sessions ADD COLUMN playback jsonb;

COMMENT ON COLUMN ferrex.auth_device_sessions.playback IS
    'What the app on this device can play, as it last reported';

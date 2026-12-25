-- One row for each time somebody watched something, for the console's history
-- and statistics. Names are kept as they were, because files and devices go
-- while their history stays. An account takes its history with it. A library
-- does so within a day, but not at once: one that comes back under the same id
-- in the meantime still has it.
CREATE TABLE ferrex.playback_history (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    device_session_id uuid,
    device text,
    platform text,
    library_id uuid NOT NULL,
    media_file_id uuid NOT NULL,
    -- The film, or the series of an episode.
    title_id uuid,
    title text NOT NULL,
    season smallint,
    episode smallint,
    started_at timestamp with time zone NOT NULL DEFAULT now(),
    ended_at timestamp with time zone NOT NULL DEFAULT now(),
    -- How long it really played, without pauses.
    seconds double precision NOT NULL DEFAULT 0 CHECK (seconds >= 0),
    position double precision,
    duration double precision,
    plays text NOT NULL,
    converted boolean NOT NULL,
    why text,
    bit_rate bigint
);
CREATE INDEX playback_history_latest
    ON ferrex.playback_history (ended_at DESC, id DESC);
CREATE INDEX playback_history_going_on
    ON ferrex.playback_history (user_id, media_file_id, ended_at DESC);

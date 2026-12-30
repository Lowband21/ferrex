-- A locally played queue may be moved to another device under the same
-- login. Restoring the queue must not turn on library history.
ALTER TABLE ferrex.catalog_play_queues
    ADD COLUMN queue_key uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    ADD COLUMN listening_station uuid UNIQUE,
    ADD COLUMN synchronized boolean NOT NULL DEFAULT false,
    ADD COLUMN playlist_station uuid,
    ADD COLUMN playlist_listens boolean NOT NULL DEFAULT true;

-- One group gets an ordered copy of the playlist. A later group evaluates
-- the current rule again. These short-lived orders never contain a rule,
-- a user's ratings or their listening history.
CREATE TABLE ferrex.catalog_playlist_runs (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    station uuid NOT NULL,
    queue_key uuid REFERENCES ferrex.catalog_play_queues(queue_key) ON DELETE CASCADE,
    saved_station uuid GENERATED ALWAYS AS (CASE WHEN queue_key IS NULL THEN station END)
        STORED REFERENCES ferrex.catalog_playlists(station) ON DELETE CASCADE,
    prior_session uuid,
    launch_edition uuid,
    launch_rendition uuid,
    prior_ms bigint NOT NULL DEFAULT 0 CHECK(prior_ms>=0),
    starter uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    shared boolean NOT NULL,
    record_listens boolean NOT NULL,
    -- Rules select a recording at most once. Only fixed orders need
    -- separate per-occurrence IDs for duplicates.
    entries uuid[],
    tracks uuid[] NOT NULL,
    slot integer NOT NULL CHECK (slot>0 AND slot<=cardinality(tracks)),
    -- Frequent joins and receipts read three scalars. Only a track
    -- change has to visit the immutable array data for this session.
    current_entry uuid GENERATED ALWAYS AS (coalesce(entries[slot],tracks[slot])) STORED NOT NULL,
    current_item uuid GENERATED ALWAYS AS (tracks[slot]) STORED NOT NULL,
    track_count integer GENERATED ALWAYS AS (cardinality(tracks)) STORED NOT NULL,
    occurrence uuid UNIQUE NOT NULL,
    media uuid NOT NULL,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    touched_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (entries IS NULL OR cardinality(tracks)=cardinality(entries))
);
CREATE INDEX playlist_runs_due ON ferrex.catalog_playlist_runs(touched_at);
CREATE INDEX playlist_runs_station ON ferrex.catalog_playlist_runs(station);

-- A null viewer identifies the shared place. Toggling progress retains
-- the bookmark on either side. A repeat has a different entry UUID.
CREATE TABLE ferrex.catalog_playlist_places (
    station uuid NOT NULL REFERENCES ferrex.catalog_playlists(station) ON DELETE CASCADE,
    viewer uuid REFERENCES ferrex.users(id) ON DELETE CASCADE,
    entry uuid NOT NULL,
    media uuid NOT NULL,
    position_ms bigint NOT NULL CHECK (position_ms>=0),
    started_at timestamptz NOT NULL,
    UNIQUE NULLS NOT DISTINCT(station,viewer)
);
CREATE INDEX catalog_playlist_places_account ON ferrex.catalog_playlist_places(viewer) WHERE viewer IS NOT NULL;

-- Each screen presents its own proof of listening. A repeated request
-- keeps its original receipt and all screens share one count per account.
ALTER TABLE ferrex.catalog_leases
    ADD COLUMN playlist_station uuid,
    ADD COLUMN playlist_occurrence uuid,
    ADD COLUMN playlist_login uuid,
    ADD CONSTRAINT playlist_login_matches CHECK ((playlist_occurrence IS NULL)=(playlist_login IS NULL)),
    ADD COLUMN playlist_revision bigint NOT NULL DEFAULT 0,
    ADD COLUMN playlist_listens boolean NOT NULL DEFAULT true,
    ADD CONSTRAINT valid_playlist_lease CHECK (
        (playlist_station IS NULL AND playlist_occurrence IS NULL AND playlist_revision=0) OR
        (playlist_station IS NOT NULL AND playlist_revision>=0 AND
         (playlist_occurrence IS NULL OR
          (continued_session IS NOT NULL AND switched_from IS NULL)))
    );

CREATE INDEX catalog_leases_playlist ON ferrex.catalog_leases(playlist_station,account_id)
    WHERE playlist_station IS NOT NULL;

-- Each screen rechecks one track on reconnect. Leave the arrays sliceable
-- without inflating a large smart order on every such read.
ALTER TABLE ferrex.catalog_playlist_runs ALTER COLUMN entries SET STORAGE EXTERNAL;
ALTER TABLE ferrex.catalog_playlist_runs ALTER COLUMN tracks SET STORAGE EXTERNAL;


CREATE INDEX catalog_runs_queue ON ferrex.catalog_playlist_runs(queue_key) WHERE queue_key IS NOT NULL;

-- Access to a queue can only narrow the rights inherited from an
-- original playlist. A guessed queue identifier never expands them.
CREATE FUNCTION ferrex.listening_sources(viewer uuid,shelf uuid)
RETURNS TABLE(station uuid,owner_id uuid,record_listens boolean,shared_progress boolean)
LANGUAGE sql STABLE AS $$
    SELECT p.station,p.owner_id,p.record_listens,p.shared_progress
      FROM ferrex.readable_playlists(viewer,shelf) p WHERE p.owner_id IS NOT NULL
    UNION ALL
    SELECT q.listening_station,q.account_id,q.playlist_listens,false
      FROM ferrex.catalog_play_queues q
     WHERE q.account_id=viewer AND q.library_id=shelf AND q.listening_station IS NOT NULL
       AND ferrex.content_account_can_read_library(viewer,shelf)
       AND (q.playlist_station IS NULL OR EXISTS (
            SELECT FROM ferrex.readable_playlists(viewer,shelf) p
             WHERE p.station=q.playlist_station AND p.record_listens=q.playlist_listens))
$$;

CREATE INDEX catalog_queues_origin ON ferrex.catalog_play_queues(playlist_station,account_id)
    WHERE playlist_station IS NOT NULL;

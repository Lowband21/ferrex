-- Channel programmes and direct playback share the library's watch state.
-- Resume instead follows the last direct write to each movie or episode.
-- Keep the same keys as the watch writer, including its legacy file aliases.
SET LOCAL search_path = ferrex, public;

CREATE TABLE user_resume_movies (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    media_uuid uuid NOT NULL,
    media_type smallint NOT NULL CHECK (media_type = 0),
    position real NOT NULL,
    duration real NOT NULL,
    last_watched bigint NOT NULL,
    PRIMARY KEY (user_id, media_uuid)
);
CREATE TABLE user_resume_episodes (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    tmdb_series_id bigint NOT NULL,
    season_number smallint NOT NULL,
    episode_number smallint NOT NULL,
    position real NOT NULL,
    duration real NOT NULL,
    last_watched bigint NOT NULL,
    is_completed boolean NOT NULL,
    PRIMARY KEY (user_id, tmdb_series_id, season_number, episode_number)
);

-- No directory edit, ticket issuance, restore or forecast can set this clock.
ALTER TABLE channels ADD COLUMN last_watched_ms bigint;
CREATE INDEX channels_recent_playback ON channels (owner_id, last_watched_ms DESC, id)
    WHERE last_watched_ms IS NOT NULL AND NOT personal_archived;

-- File aliases are checked both by the watch writer and for each distinct
-- programme in a summary batch. The library-first keys do not serve this lookup.
CREATE INDEX media_files_by_media_id ON media_files (media_id, id);

-- Recover observed playback from receipts, including old finite accounts
-- without identified viewings. Reusing a sample for a control counts once.
WITH signals AS (
    SELECT owner_id, created_at,
        COALESCE(request #> '{command,command,observation}',
                 request #> '{personal_command,command,observation}') sample
    FROM channel_receipts
), first_seen AS (
    SELECT owner_id, COALESCE(sample #>> '{ticket,channel_id}',
                              sample #>> '{ticket,ticket,channel_id}') channel,
        min(created_at) observed
    FROM signals
    WHERE sample IS NOT NULL AND sample <> 'null'::jsonb
    GROUP BY owner_id, channel, sample
), observed AS (
    SELECT owner_id, channel, observed FROM first_seen
    UNION ALL
    SELECT owner_id, channel_id::text, created_at FROM watch_viewings
    WHERE channel_id IS NOT NULL AND (event_sequence IS NOT NULL OR duration_ms IS NOT NULL
                                     OR position_ms > 0 OR completion_recorded)
), recent AS (
    SELECT owner_id, channel, max(observed) observed FROM observed GROUP BY owner_id, channel
)
UPDATE channels c SET last_watched_ms = (extract(epoch FROM r.observed)*1000)::bigint
FROM recent r WHERE r.owner_id=c.owner_id AND r.channel=c.id::text;

-- Keep untagged legacy progress. When an identified channel was the last
-- writer, recover the latest confirmed direct sample, if any, in its place.
-- An independent viewing never wrote the shared progress tables.
CREATE TEMP TABLE resume_channel_writes ON COMMIT DROP AS
SELECT m.owner_id, m.canonical_media_key, v.media_id
FROM watch_ordinary_mutations m JOIN watch_viewings v
    ON v.owner_id=m.owner_id AND v.viewing_id=m.last_viewing_id
WHERE v.channel_id IS NOT NULL AND v.progress_policy='ordinary';

INSERT INTO user_resume_movies
SELECT p.user_id,p.media_uuid,p.media_type,p.position,p.duration,p.last_watched
FROM user_watch_progress p
WHERE p.media_type=0 AND NOT EXISTS (
    SELECT 1 FROM resume_channel_writes c
    WHERE c.owner_id=p.user_id AND c.media_id->>'Movie'=p.media_uuid::text);

INSERT INTO user_resume_episodes
SELECT p.user_id,p.tmdb_series_id,p.season_number,p.episode_number,
       p.position,p.duration,p.last_watched,p.is_completed
FROM user_episode_state p
WHERE NOT EXISTS (
    SELECT 1 FROM resume_channel_writes c WHERE c.owner_id=p.user_id
      AND c.canonical_media_key=concat('v1:tmdb:episode:',p.tmdb_series_id,':',p.season_number,':',p.episode_number));

-- Manual changes supersede earlier direct playback. In particular a
-- manual clear must not resurrect an older position when a channel later
-- plays the same title. Compensated commands have no lasting effect.
WITH direct AS (
    SELECT v.owner_id,v.media_id,v.canonical_media_key,v.position_ms,v.duration_ms,
           v.completion_recorded,r.created_at,r.command_id
    FROM resume_channel_writes c JOIN watch_viewings v USING (owner_id,canonical_media_key)
    JOIN watch_command_receipts r ON r.owner_id=v.owner_id
        AND r.request->>'viewing_id'=v.viewing_id::text AND r.request ? 'ordinary_observation'
    WHERE v.channel_id IS NULL AND (v.completion_recorded OR v.duration_ms > 0)
    UNION ALL
    SELECT e.owner_id,e.media_id,e.canonical_media_key,0,NULL,
           e.kind='manual_watched',e.created_at,e.event_id
    FROM resume_channel_writes c JOIN watch_events e USING (owner_id,canonical_media_key)
    WHERE e.kind IN ('manual_watched','manual_unwatched') AND e.undone_by IS NULL
), samples AS (
    SELECT DISTINCT ON (owner_id,canonical_media_key)
        owner_id,media_id,canonical_media_key,position_ms,duration_ms,completion_recorded,
        (extract(epoch FROM created_at)*1000)::bigint watched
    FROM direct
    ORDER BY owner_id,canonical_media_key,created_at DESC,command_id
), movies AS (
    INSERT INTO user_resume_movies
    SELECT owner_id,(media_id->>'Movie')::uuid,0,position_ms/1000.0,duration_ms/1000.0,watched
    FROM samples WHERE media_id ? 'Movie' AND NOT completion_recorded AND duration_ms > 0
    ON CONFLICT DO NOTHING
)
INSERT INTO user_resume_episodes
SELECT owner_id,split_part(canonical_media_key,':',4)::bigint,
       split_part(canonical_media_key,':',5)::smallint,split_part(canonical_media_key,':',6)::smallint,
       position_ms/1000.0,coalesce(duration_ms,0)/1000.0,watched,completion_recorded
FROM samples WHERE media_id ? 'Episode' AND (completion_recorded OR duration_ms > 0)
ON CONFLICT DO NOTHING;

-- The writer scopes this setting to just the shared progress update, including
-- its cleanup deletes. A switch can also write direct progress in the same tx.
CREATE FUNCTION project_movie_resume() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, public AS $$
BEGIN
    IF current_setting('ferrex.channel_progress',true)='on' THEN RETURN NULL; END IF;
    IF coalesce(NEW.media_type,OLD.media_type)<>0 THEN RETURN NULL; END IF;
    -- A previous channel write can already have removed legacy file keys
    -- from shared progress. A later direct write must retire those saved
    -- aliases even when there is no longer a corresponding global DELETE.
    DELETE FROM user_resume_movies r USING media_files f
    WHERE r.user_id=coalesce(NEW.user_id,OLD.user_id)
      AND f.media_id=coalesce(NEW.media_uuid,OLD.media_uuid)
      AND f.media_type='movie' AND f.id<>f.media_id AND r.media_uuid=f.id;
    IF TG_OP='DELETE' THEN
        IF TG_TABLE_NAME='user_watch_progress' OR NOT EXISTS (
            SELECT FROM user_watch_progress WHERE user_id=OLD.user_id AND media_uuid=OLD.media_uuid) THEN
            DELETE FROM user_resume_movies WHERE user_id=OLD.user_id AND media_uuid=OLD.media_uuid;
        END IF;
    ELSE
        IF TG_TABLE_NAME='user_completed_media' THEN
            DELETE FROM user_resume_movies WHERE user_id=NEW.user_id AND media_uuid=NEW.media_uuid;
        ELSE
            INSERT INTO user_resume_movies
            VALUES (NEW.user_id,NEW.media_uuid,0,NEW.position,NEW.duration,NEW.last_watched)
            ON CONFLICT (user_id,media_uuid) DO UPDATE SET
                position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched;
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER movie_resume AFTER INSERT OR UPDATE OR DELETE ON user_watch_progress
    FOR EACH ROW EXECUTE FUNCTION project_movie_resume();
CREATE TRIGGER movie_completion_resume AFTER INSERT OR UPDATE OR DELETE ON user_completed_media
    FOR EACH ROW EXECUTE FUNCTION project_movie_resume();

CREATE FUNCTION project_episode_resume() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, public AS $$
BEGIN
    IF current_setting('ferrex.channel_progress',true)='on' THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN
        DELETE FROM user_resume_episodes WHERE user_id=OLD.user_id AND tmdb_series_id=OLD.tmdb_series_id
            AND season_number=OLD.season_number AND episode_number=OLD.episode_number;
    ELSE
        INSERT INTO user_resume_episodes
        VALUES (NEW.user_id,NEW.tmdb_series_id,NEW.season_number,NEW.episode_number,
                NEW.position,NEW.duration,NEW.last_watched,NEW.is_completed)
        ON CONFLICT (user_id,tmdb_series_id,season_number,episode_number) DO UPDATE SET
            position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched,
            is_completed=excluded.is_completed;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER episode_resume AFTER INSERT OR UPDATE OR DELETE ON user_episode_state
    FOR EACH ROW EXECUTE FUNCTION project_episode_resume();

-- Retire issued Resume windows when the direct projection first takes over.
UPDATE catalog_index_watch_sequence SET sequence=sequence+1;

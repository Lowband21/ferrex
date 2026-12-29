-- A local film or series is a normal reference in a normal library. The
-- absence of a provider link is explicit, including in stored metadata.
-- Existing watch keys, matches and memberships stay in place.
-- Survives Start Over like known_titles. A reimport with the same subject
-- UUID must resolve to the same watch key, even after a partial scan.
CREATE TABLE ferrex.local_watch_subjects (
    item_id uuid PRIMARY KEY,
    watch_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE
);
CREATE FUNCTION ferrex.local_subject(item uuid) RETURNS bigint
LANGUAGE plpgsql VOLATILE STRICT AS $body$
DECLARE found_id bigint;
BEGIN
    SELECT watch_id INTO found_id FROM ferrex.local_watch_subjects WHERE item_id=item;
    IF FOUND THEN RETURN found_id; END IF;
    INSERT INTO ferrex.local_watch_subjects(item_id) VALUES (item)
        ON CONFLICT (item_id) DO UPDATE SET item_id=excluded.item_id
        RETURNING watch_id INTO found_id;
    RETURN found_id;
END $body$;
ALTER TABLE ferrex.movie_references
    ALTER COLUMN tmdb_id DROP NOT NULL,
    ADD COLUMN local_watch_id bigint CHECK (local_watch_id > 0),
    ADD CONSTRAINT movie_has_source CHECK (num_nonnulls(tmdb_id,local_watch_id)=1);
ALTER TABLE ferrex.series ADD COLUMN local_watch_id bigint CHECK (local_watch_id > 0),
    ADD CONSTRAINT series_source_exclusive CHECK (tmdb_id IS NULL OR local_watch_id IS NULL);
CREATE UNIQUE INDEX movie_local_subject ON ferrex.movie_references(local_watch_id)
    WHERE local_watch_id IS NOT NULL;
CREATE UNIQUE INDEX series_local_subject ON ferrex.series(local_watch_id)
    WHERE local_watch_id IS NOT NULL;
ALTER TABLE ferrex.season_references ALTER COLUMN tmdb_series_id DROP NOT NULL;
ALTER TABLE ferrex.episode_references ALTER COLUMN tmdb_series_id DROP NOT NULL;
ALTER TABLE ferrex.movie_metadata ALTER COLUMN tmdb_id DROP NOT NULL;
ALTER TABLE ferrex.series_metadata ALTER COLUMN tmdb_id DROP NOT NULL;
ALTER TABLE ferrex.season_metadata ALTER COLUMN tmdb_id DROP NOT NULL;
ALTER TABLE ferrex.episode_metadata ALTER COLUMN tmdb_id DROP NOT NULL;

-- A second namespace for the ordinary watch ledger and channel cursors.
-- Identical numbers from different sources never address the same history.
ALTER TABLE ferrex.channel_shared_cursors
    DROP CONSTRAINT channel_shared_cursors_canonical_key_check,
    ADD CONSTRAINT channel_shared_cursors_canonical_key_check CHECK
        (canonical_key ~ '^v1:(tmdb|local):(series|movie):[1-9][0-9]*$');
ALTER TABLE ferrex.channel_independent_selections
    DROP CONSTRAINT channel_independent_selections_canonical_series_key_check,
    ADD CONSTRAINT channel_independent_selections_canonical_series_key_check CHECK
        (canonical_series_key ~ '^v1:(tmdb|local):series:[1-9][0-9]*$');
ALTER TABLE ferrex.watch_viewings
    DROP CONSTRAINT watch_viewings_canonical_media_key_check,
    ADD CONSTRAINT watch_viewings_canonical_media_key_check CHECK
        (canonical_media_key ~ '^v1:(tmdb|local):(movie:[1-9][0-9]*|episode:[1-9][0-9]*:[0-9]+:[0-9]+)$');
ALTER TABLE ferrex.user_global_watch_state
    DROP CONSTRAINT user_global_watch_state_canonical_media_key_check,
    ADD CONSTRAINT user_global_watch_state_canonical_media_key_check CHECK
        (canonical_media_key ~ '^v1:(tmdb|local):(movie:[1-9][0-9]*|episode:[1-9][0-9]*:[0-9]+:[0-9]+)$');

CREATE FUNCTION ferrex.film_watch_key(provider bigint, local_id bigint)
    RETURNS text LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN provider > 0 THEN 'v1:tmdb:movie:' || provider
                WHEN provider IS NULL AND local_id > 0 THEN 'v1:local:movie:' || local_id END
$$;
CREATE FUNCTION ferrex.episode_watch_key(provider bigint, local_id bigint, season integer, episode integer)
    RETURNS text LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN provider > 0 THEN 'v1:tmdb:episode:' || provider
                WHEN provider IS NULL AND local_id > 0 THEN 'v1:local:episode:' || local_id END
           || ':' || season || ':' || episode
$$;

-- Local files already write the ordinary per-media position and completion
-- tables. This projection lets series navigation read those same rows, while
-- the provider-specific episode table stays untouched.
CREATE VIEW ferrex.local_episode_progress AS
SELECT e.id AS episode_id,e.series_id,e.season_number,e.episode_number,
       p.user_id,p.position,p.duration,p.last_watched,false AS is_completed
  FROM ferrex.user_watch_progress p
  JOIN ferrex.episode_references e ON e.id=p.media_uuid AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL
 WHERE p.media_type=3
UNION ALL
SELECT e.id,e.series_id,e.season_number,e.episode_number,
       c.user_id,0::real,0::real,c.completed_at,true
  FROM ferrex.user_completed_media c
  JOIN ferrex.episode_references e ON e.id=c.media_uuid AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL
 WHERE c.media_type=3 AND NOT EXISTS (
    SELECT 1 FROM ferrex.user_watch_progress p WHERE p.user_id=c.user_id AND p.media_uuid=c.media_uuid
 );

-- Channel observations must not displace a direct Resume slot. Mirror
-- the direct projection in 074 using the ordinary episode UUID here.
CREATE TABLE ferrex.user_resume_local_episodes (
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    episode_id uuid NOT NULL,
    position real NOT NULL,
    duration real NOT NULL,
    last_watched bigint NOT NULL,
    is_completed boolean NOT NULL,
    PRIMARY KEY (user_id,episode_id)
);
CREATE FUNCTION ferrex.project_local_episode_resume() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, public AS $$
DECLARE
    viewer uuid := coalesce(NEW.user_id,OLD.user_id);
    item uuid := coalesce(NEW.media_uuid,OLD.media_uuid);
BEGIN
    IF coalesce(NEW.media_type,OLD.media_type)<>3
       OR current_setting('ferrex.channel_progress',true)='on'
       OR NOT EXISTS (SELECT FROM episode_references WHERE id=item AND tmdb_series_id IS NULL)
    THEN RETURN NULL; END IF;
    INSERT INTO user_resume_local_episodes
        SELECT user_id,episode_id,position,duration,last_watched,is_completed
          FROM local_episode_progress WHERE user_id=viewer AND episode_id=item
        ON CONFLICT (user_id,episode_id) DO UPDATE SET
            position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched,
            is_completed=excluded.is_completed;
    IF NOT FOUND THEN
        DELETE FROM user_resume_local_episodes WHERE user_id=viewer AND episode_id=item;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER local_episode_progress_resume AFTER INSERT OR UPDATE OR DELETE ON ferrex.user_watch_progress
    FOR EACH ROW EXECUTE FUNCTION ferrex.project_local_episode_resume();
CREATE TRIGGER local_episode_completion_resume AFTER INSERT OR UPDATE OR DELETE ON ferrex.user_completed_media
    FOR EACH ROW EXECUTE FUNCTION ferrex.project_local_episode_resume();

-- Look up the same episode for Home, a paired client and ordinary Resume.
CREATE VIEW ferrex.episode_resume_history AS
SELECT w.user_id,e.id AS episode_id,w.position,w.duration,w.last_watched,w.is_completed
  FROM ferrex.user_resume_episodes w
  JOIN ferrex.episode_references e ON e.tmdb_series_id=w.tmdb_series_id
     AND e.season_number=w.season_number AND e.episode_number=w.episode_number
UNION ALL
SELECT w.user_id,w.episode_id,w.position,w.duration,w.last_watched,w.is_completed
  FROM ferrex.user_resume_local_episodes w
  JOIN ferrex.episode_references e ON e.id=w.episode_id AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.tmdb_id IS NULL AND s.local_watch_id IS NOT NULL;

CREATE OR REPLACE VIEW ferrex.profile_episodes AS
SELECT s.library_id,e.series_id,e.id,e.season_number,e.episode_number,
       m.source #> '{sidecar,anime}' AS evidence
  FROM ferrex.series s
  JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled AND l.anime_profile
       AND l.library_type='tvshows' AND l.private_owner_id IS NULL
  JOIN ferrex.episode_references e ON e.series_id=s.id AND (e.tmdb_series_id=s.tmdb_id OR
       (s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL AND e.tmdb_series_id IS NULL))
  JOIN ferrex.media_files f ON f.id=e.file_id AND f.library_id=s.library_id
       AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
  LEFT JOIN ferrex.episode_file_memberships m ON m.file_id=f.id AND m.episode_id=e.id
 WHERE current_setting('ferrex.catalog_anime',true)='on'
   AND (f.media_id=e.id OR m.episode_id IS NOT NULL);

-- Local evidence describes a published title with no external claim. Keep
-- ambiguous names in the same review queue as any other video.
ALTER TABLE ferrex.match_decisions
    DROP CONSTRAINT match_decisions_how_check,
    DROP CONSTRAINT match_decisions_check,
    ADD CONSTRAINT match_decisions_how_check CHECK (how IN (
        'correction','id','kept','title_and_year','title_and_near_year',
        'title_only','other_title','none','tie','local')),
    ADD CONSTRAINT match_decisions_check CHECK (
        CASE WHEN how='local' THEN chosen IS NULL AND said ? 'local_item' AND ((media_id IS NULL AND grade='unmatched') OR (media_id IS NOT NULL AND grade='likely'))
             ELSE (chosen IS NULL) = (grade='unmatched') END);

-- Review of a local release uses the ordinary decision and verdict. The
-- proposal saved with that verdict is the approval. It is never a provider
-- number, and applies only at the reviewed path in this library.
ALTER TABLE ferrex.match_verdicts
    DROP CONSTRAINT match_verdicts_verdict_check,
    ADD CONSTRAINT match_verdicts_verdict_check
        CHECK (verdict IN ('choose','confirm','ignore','trailer','local')),
    DROP CONSTRAINT match_verdicts_check,
    ADD CONSTRAINT match_verdicts_check
        CHECK (tmdb_id IS NOT NULL OR verdict IN ('ignore','trailer','local')),
    ADD CONSTRAINT match_local_proposal CHECK
        (verdict <> 'local' OR (tmdb_id IS NULL AND subject IS NULL AND place=path AND
          (before #>> '{decision,path}'=path) IS TRUE AND
         (before #>> '{decision,how}'='local' AND before #> '{decision,said}' ? 'local_item') IS TRUE));
CREATE INDEX match_local_item ON ferrex.match_verdicts(
    library_id, (before #>> '{decision,said,local_item}')
) WHERE verdict='local';

-- A previous answer cannot hide a changed proposal. In particular it never
-- covers another disk that happens to have a file with this relative name.
CREATE OR REPLACE VIEW ferrex.match_verdict_paths AS
SELECT ferrex.place_id(said.library_id, one.path) AS id, said.verdict
FROM ferrex.match_verdicts said
CROSS JOIN LATERAL (
    SELECT said.path
    UNION
    SELECT ferrex.paths_at(said.library_id, said.place)
) AS one(path)
WHERE said.verdict <> 'local' OR (
  one.path=said.path AND NOT EXISTS (
      SELECT FROM ferrex.match_decisions d WHERE d.id=said.id
        AND (d.how <> 'local' OR d.said IS DISTINCT FROM said.before #> '{decision,said}')
  )
);

-- Hold the verdict until the catalog write commits. A concurrent withdrawal
-- can either prevent publication or follow a completed one.
CREATE FUNCTION ferrex.hold_local_verdict(library uuid, item uuid, kind text, name text)
RETURNS boolean LANGUAGE plpgsql VOLATILE AS $body$
BEGIN
    PERFORM 1 FROM ferrex.match_verdicts v
     WHERE v.library_id=library AND v.verdict='local'
       AND v.before #>> '{decision,said,local_item}'=item::text
       AND v.before #>> '{decision,subject}'=kind
       AND v.before #>> '{decision,path}'=v.path
       AND v.before #>> '{decision,said,local_episode_of}' IS NULL
       AND (name IS NULL OR v.before #>> '{decision,said,title,value}'=name)
    FOR SHARE;
    RETURN FOUND;
END $body$;

-- Only provider matches may follow a relative name to another disk. Keep
-- local decisions at the exact approved path through library root edits.
CREATE OR REPLACE FUNCTION ferrex.match_verdicts_placed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.match_verdicts said
    SET place = moved.place
    FROM (
        SELECT DISTINCT ON (here.place) known.path, here.place
        FROM ferrex.match_verdicts known,
             ferrex.place_in(NEW.id, known.path) AS here(place)
        WHERE known.library_id = NEW.id AND here.place <> known.path AND known.verdict <> 'local'
        ORDER BY here.place, known.decided_at DESC
    ) moved
    WHERE said.library_id = NEW.id AND said.path = moved.path
      AND said.place <> moved.place
      AND NOT EXISTS (
          SELECT
          FROM ferrex.match_verdicts other
          WHERE other.library_id = NEW.id AND other.place = moved.place
      );
    RETURN NULL;
END $$;

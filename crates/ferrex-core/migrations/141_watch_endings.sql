-- Only ordinary, individually identified deliveries can carry a server-verified
-- ending. Keep these facts independent of the live map: a rescan cannot change
-- an old watch event or reinterpret its last decoder sample.
SET LOCAL search_path = ferrex, public;

ALTER TABLE watch_viewings
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_revision uuid,
    ADD COLUMN ending_duration_ms bigint,
    ADD COLUMN finish_at_ms bigint,
    ADD COLUMN first_roll_ms bigint,
    ADD COLUMN ending_watch_revision bigint,
    ADD COLUMN last_report_at timestamptz,
    ADD COLUMN last_confirmed_at timestamptz,
    ADD CONSTRAINT ordinary_ending_binding CHECK (
        (ending_file_id IS NULL AND ending_revision IS NULL AND ending_duration_ms IS NULL
         AND finish_at_ms IS NULL AND first_roll_ms IS NULL AND ending_watch_revision IS NULL
         AND last_report_at IS NULL AND last_confirmed_at IS NULL)
        OR
        (ending_file_id IS NOT NULL AND ending_revision IS NOT NULL
         AND ending_duration_ms IS NOT NULL AND ending_duration_ms > 0
         AND finish_at_ms IS NOT NULL AND finish_at_ms BETWEEN 0 AND ending_duration_ms
         AND (first_roll_ms IS NULL OR first_roll_ms BETWEEN 0 AND ending_duration_ms)
         AND ending_watch_revision IS NOT NULL AND ending_watch_revision >= 0
         AND last_report_at IS NOT NULL AND progress_policy='ordinary'
         AND channel_id IS NULL AND channel_screen IS NULL)
    );
CREATE INDEX watch_endings_due ON watch_viewings(last_report_at, owner_id, viewing_id)
    WHERE ending_file_id IS NOT NULL AND NOT playback_closed;
-- Include an active delivery before the first sample, so withdrawing
-- markers cannot change its clock during a retry or quality switch.
CREATE INDEX watch_ending_returns ON watch_viewings(owner_id, ending_file_id, last_confirmed_at DESC)
    WHERE ending_file_id IS NOT NULL;

-- An unfinished, mapped sample can be inside the last minute. Persist the
-- decision alongside the sample, including in the direct-only projections
-- used by Home. A null binding retains the old configurable thresholds.
ALTER TABLE user_watch_progress
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_source_revision uuid,
    ADD COLUMN reached_credits boolean,
    ADD CHECK ((ending_file_id IS NULL) = (ending_source_revision IS NULL));
ALTER TABLE user_resume_movies
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_source_revision uuid,
    ADD CHECK ((ending_file_id IS NULL) = (ending_source_revision IS NULL));
ALTER TABLE user_episode_state
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_source_revision uuid,
    ADD COLUMN reached_credits boolean,
    ADD CHECK ((ending_file_id IS NULL) = (ending_source_revision IS NULL));
ALTER TABLE user_resume_episodes
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_source_revision uuid,
    ADD COLUMN reached_credits boolean,
    ADD CHECK ((ending_file_id IS NULL) = (ending_source_revision IS NULL));

ALTER TABLE user_resume_local_episodes
    ADD COLUMN ending_file_id uuid,
    ADD COLUMN ending_source_revision uuid,
    ADD COLUMN reached_credits boolean,
    ADD CHECK ((ending_file_id IS NULL) = (ending_source_revision IS NULL));

-- Local episodes store the direct stop by UUID, independent of channel
-- progress. Preserve that boundary when projecting the cut and roll state.
CREATE OR REPLACE VIEW ferrex.local_episode_progress AS
SELECT e.id AS episode_id,e.series_id,e.season_number,e.episode_number,
       p.user_id,p.position,p.duration,p.last_watched,false AS is_completed,
       p.ending_file_id,p.ending_source_revision,p.reached_credits
  FROM ferrex.user_watch_progress p
  JOIN ferrex.episode_references e ON e.id=p.media_uuid AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL
 WHERE p.media_type=3
UNION ALL
SELECT e.id,e.series_id,e.season_number,e.episode_number,
       c.user_id,0::real,0::real,c.completed_at,true,NULL::uuid,NULL::uuid,NULL::boolean
  FROM ferrex.user_completed_media c
  JOIN ferrex.episode_references e ON e.id=c.media_uuid AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL
 WHERE c.media_type=3 AND NOT EXISTS (
    SELECT 1 FROM ferrex.user_watch_progress p WHERE p.user_id=c.user_id AND p.media_uuid=c.media_uuid
 );

CREATE OR REPLACE FUNCTION ferrex.project_local_episode_resume() RETURNS trigger LANGUAGE plpgsql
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
        (user_id,episode_id,position,duration,last_watched,is_completed,
         ending_file_id,ending_source_revision,reached_credits)
        SELECT user_id,episode_id,position,duration,last_watched,is_completed,
               ending_file_id,ending_source_revision,reached_credits
          FROM local_episode_progress WHERE user_id=viewer AND episode_id=item
        ON CONFLICT (user_id,episode_id) DO UPDATE SET
            position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched,
            is_completed=excluded.is_completed,ending_file_id=excluded.ending_file_id,
            ending_source_revision=excluded.ending_source_revision,reached_credits=excluded.reached_credits;
    IF NOT FOUND THEN
        DELETE FROM user_resume_local_episodes WHERE user_id=viewer AND episode_id=item;
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE VIEW ferrex.episode_resume_history AS
SELECT w.user_id,e.id AS episode_id,w.position,w.duration,w.last_watched,w.is_completed,
       w.ending_file_id,w.ending_source_revision,w.reached_credits,
       e.series_id,e.season_id,w.tmdb_series_id,w.season_number,w.episode_number,e.file_id,e.discovered_at
  FROM ferrex.user_resume_episodes w
  JOIN ferrex.episode_references e ON e.tmdb_series_id=w.tmdb_series_id
     AND e.season_number=w.season_number AND e.episode_number=w.episode_number
UNION ALL
SELECT w.user_id,w.episode_id,w.position,w.duration,w.last_watched,w.is_completed,
       w.ending_file_id,w.ending_source_revision,w.reached_credits,
       e.series_id,e.season_id,NULL::bigint,e.season_number,e.episode_number,e.file_id,e.discovered_at
  FROM ferrex.user_resume_local_episodes w
  JOIN ferrex.episode_references e ON e.id=w.episode_id AND e.tmdb_series_id IS NULL
  JOIN ferrex.series s ON s.id=e.series_id AND s.tmdb_id IS NULL AND s.local_watch_id IS NOT NULL;

-- A media_files row may survive a physical replacement, even one of the
-- same runtime. A missing/stale observation hides its pending sample without
-- rewriting it. Metadata edits leave the source revision intact.
-- Keep the common unbound case out of the catalog lookup entirely. The
-- small outer SQL expression inlines at callers. STRICT also guards the
-- inner probe when a nullable join supplies no marker binding.
CREATE FUNCTION ferrex.watch_bound_source_current(file_id uuid, source_revision uuid)
RETURNS boolean LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT EXISTS (
        SELECT FROM ferrex.playback_markers p
        JOIN ferrex.playback_marker_sources s ON s.file_id=p.file_id AND s.media_id=p.media_id
        WHERE p.file_id=$1 AND p.source_revision=$2 AND NOT p.stale
    )
$$;

CREATE FUNCTION ferrex.watch_source_current(file_id uuid, source_revision uuid)
RETURNS boolean LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT $1 IS NULL OR ferrex.watch_bound_source_current($1,$2)
$$;

-- Invalidate only affected Home windows when a cut becomes stale, returns
-- to service or is replaced. Direct projections can differ from a channel's
-- most recent write to ordinary progress.
CREATE INDEX watch_progress_cut ON user_watch_progress(ending_file_id,user_id)
    WHERE ending_file_id IS NOT NULL;
CREATE INDEX resume_movie_cut ON user_resume_movies(ending_file_id,user_id)
    WHERE ending_file_id IS NOT NULL;
CREATE INDEX resume_episode_cut ON user_resume_episodes(ending_file_id,user_id)
    WHERE ending_file_id IS NOT NULL;

CREATE INDEX resume_local_episode_cut ON user_resume_local_episodes(ending_file_id,user_id)
    WHERE ending_file_id IS NOT NULL;

CREATE FUNCTION ferrex.invalidate_watch_cut() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, pg_catalog AS $$
BEGIN
    IF TG_OP='UPDATE' AND NEW.source_revision=OLD.source_revision
        AND NEW.stale=OLD.stale THEN RETURN NULL; END IF;
    UPDATE catalog_index_watch_sequence SET sequence=sequence+1
    WHERE account_id IN (
        SELECT user_id FROM user_watch_progress WHERE ending_file_id=OLD.file_id
        UNION SELECT user_id FROM user_resume_movies WHERE ending_file_id=OLD.file_id
        UNION SELECT user_id FROM user_resume_episodes WHERE ending_file_id=OLD.file_id
        UNION SELECT user_id FROM user_resume_local_episodes WHERE ending_file_id=OLD.file_id
    );
    RETURN NULL;
END $$;
CREATE TRIGGER invalidate_watch_cut AFTER UPDATE OR DELETE ON playback_markers
    FOR EACH ROW EXECUTE FUNCTION ferrex.invalidate_watch_cut();

-- 001 unconditionally promoted >95% before the upsert. It could discard
-- a pending bookmark when the configured threshold was higher or a later
-- scene was present. The watch writer already classifies every sample.
-- Restores, Undo and identity transfers copy the decision without a new one.
DROP TRIGGER move_completed_items ON user_watch_progress;

CREATE OR REPLACE FUNCTION project_movie_resume() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, public AS $$
BEGIN
    IF current_setting('ferrex.channel_progress',true)='on' THEN RETURN NULL; END IF;
    IF coalesce(NEW.media_type,OLD.media_type)<>0 THEN RETURN NULL; END IF;
    -- Resolve this movie's file aliases once before touching the user's
    -- Resume rows. During a bulk restore with no planner statistics a
    -- joined DELETE can scan every bookmark on each new row.
    DELETE FROM user_resume_movies
    WHERE user_id=coalesce(NEW.user_id,OLD.user_id)
      AND media_uuid=ANY(ARRAY(
          SELECT f.id FROM media_files f
          WHERE f.media_id=coalesce(NEW.media_uuid,OLD.media_uuid)
            AND f.media_type='movie' AND f.id<>f.media_id));
    IF TG_OP='DELETE' THEN
        IF TG_TABLE_NAME='user_watch_progress' OR NOT EXISTS (
            SELECT FROM user_watch_progress WHERE user_id=OLD.user_id AND media_uuid=OLD.media_uuid) THEN
            DELETE FROM user_resume_movies WHERE user_id=OLD.user_id AND media_uuid=OLD.media_uuid;
        END IF;
    ELSIF TG_TABLE_NAME='user_completed_media' THEN
        DELETE FROM user_resume_movies WHERE user_id=NEW.user_id AND media_uuid=NEW.media_uuid;
    ELSE
        INSERT INTO user_resume_movies
            (user_id,media_uuid,media_type,position,duration,last_watched,ending_file_id,ending_source_revision)
        VALUES (NEW.user_id,NEW.media_uuid,0,NEW.position,NEW.duration,NEW.last_watched,NEW.ending_file_id,NEW.ending_source_revision)
        ON CONFLICT (user_id,media_uuid) DO UPDATE SET
            position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched,
            ending_file_id=excluded.ending_file_id,ending_source_revision=excluded.ending_source_revision;
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION project_episode_resume() RETURNS trigger LANGUAGE plpgsql
SET search_path = ferrex, public AS $$
BEGIN
    IF current_setting('ferrex.channel_progress',true)='on' THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN
        DELETE FROM user_resume_episodes WHERE user_id=OLD.user_id AND tmdb_series_id=OLD.tmdb_series_id
            AND season_number=OLD.season_number AND episode_number=OLD.episode_number;
    ELSE
        INSERT INTO user_resume_episodes
            (user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,
             is_completed,ending_file_id,ending_source_revision,reached_credits)
        VALUES (NEW.user_id,NEW.tmdb_series_id,NEW.season_number,NEW.episode_number,
                NEW.position,NEW.duration,NEW.last_watched,NEW.is_completed,
                NEW.ending_file_id,NEW.ending_source_revision,NEW.reached_credits)
        ON CONFLICT (user_id,tmdb_series_id,season_number,episode_number) DO UPDATE SET
            position=excluded.position,duration=excluded.duration,last_watched=excluded.last_watched,
            is_completed=excluded.is_completed,ending_file_id=excluded.ending_file_id,
            ending_source_revision=excluded.ending_source_revision,reached_credits=excluded.reached_credits;
    END IF;
    RETURN NULL;
END $$;

-- The same position can change its eligibility or its place in a series
-- when a binding or roll changes. Keep the statement-level fence in 049
-- and continue ignoring maintenance-only writes to last_media_uuid.
CREATE OR REPLACE FUNCTION ferrex.catalog_index_invalidate_episode_watch() RETURNS trigger
LANGUAGE plpgsql SET search_path = ferrex, pg_catalog AS $$
DECLARE fields text := 'r.user_id,r.tmdb_series_id,r.season_number,r.episode_number,r.position,r.duration,r.last_watched,r.is_completed,
                        r.ending_file_id,r.ending_source_revision,r.reached_credits';
        source text;
BEGIN
    source := CASE TG_OP
        WHEN 'INSERT' THEN 'SELECT '||fields||' FROM new_rows r'
        WHEN 'DELETE' THEN 'SELECT '||fields||' FROM old_rows r'
        ELSE 'WITH old_projected AS MATERIALIZED(SELECT '||fields||' FROM old_rows r),
                   new_projected AS MATERIALIZED(SELECT '||fields||' FROM new_rows r)
              (SELECT * FROM old_projected EXCEPT SELECT * FROM new_projected)
              UNION (SELECT * FROM new_projected EXCEPT SELECT * FROM old_projected)'
    END;
    EXECUTE 'INSERT INTO catalog_index_watch_sequence(account_id,sequence)
        SELECT DISTINCT user_id,1 FROM ('||source||') r JOIN users u ON u.id=r.user_id ORDER BY user_id
        ON CONFLICT(account_id) DO UPDATE SET sequence=catalog_index_watch_sequence.sequence+1';
    RETURN NULL;
END $$;

CREATE FUNCTION ferrex.can_resume_watch(
    elapsed real, runtime real, mapped boolean, min_position real,
    min_ratio real, min_remaining real, completion real
) RETURNS boolean LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT runtime > 0 AND runtime < 'Infinity'::real AND elapsed < 'Infinity'::real
       AND elapsed >= min_position AND elapsed/nullif(runtime,0) >= min_ratio
       AND (mapped OR (runtime-elapsed >= min_remaining AND elapsed/nullif(runtime,0) < completion))
$$;

-- Rank each series once, before choosing a card. An episode reference is
-- unique at (series_id,season_number,episode_number). Provider aliases in
-- distinct libraries have independent windows. Grouping by coordinates also
-- keeps a same-numbered copy from displacing the viewer's current episode.
-- Scope both parts of episode_resume_history before the window, including
-- the single-series read used by the detail page.
CREATE FUNCTION ferrex.ranked_episode_history(
    viewer uuid, allowed uuid[], selected uuid[]
)
RETURNS TABLE(
    library_id uuid, series_id uuid, episode_id uuid, file_id uuid,
    season_number smallint, episode_number smallint, discovered_at timestamptz,
    elapsed real, runtime real, last_watched bigint, is_completed boolean,
    mapped boolean, profiled boolean, displaced boolean, watch_key text
)
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    WITH stops AS (
        SELECT s.library_id,w.series_id,w.episode_id,w.file_id,w.season_number,w.episode_number,
               w.discovered_at,w.position,w.duration,w.last_watched,w.is_completed,
               ferrex.episode_watch_key(w.tmdb_series_id,s.local_watch_id,w.season_number,w.episode_number) AS watch_key,
               w.ending_file_id IS NOT NULL AS mapped,l.anime_profile AS profiled,
               NOT l.anime_profile AND w.season_number>0 AND w.episode_number>0 AS ordinary,
               CASE WHEN w.ending_file_id IS NOT NULL THEN w.reached_credits
                    ELSE w.duration>0 AND w.duration<'Infinity'::real
                     AND w.position/nullif(w.duration,0)>=0.85 AND w.duration-w.position BETWEEN 0 AND 180
               END AS near_end
        FROM (
            -- A prepared detail query must keep a usable series index
            -- even when its provider ID is absent. On Home only the first
            -- branch survives, and there is no series list to build.
            SELECT * FROM ferrex.episode_resume_history WHERE selected IS NULL
            UNION ALL
            SELECT * FROM ferrex.episode_resume_history
            WHERE selected IS NOT NULL AND series_id=ANY(selected)
        ) w
        JOIN ferrex.series s ON s.id=w.series_id AND s.tmdb_id IS NOT DISTINCT FROM w.tmdb_series_id
        JOIN ferrex.libraries l ON l.id=s.library_id
        JOIN ferrex.season_references sr ON sr.id=w.season_id AND sr.series_id=s.id
          AND sr.library_id=s.library_id AND sr.season_number=w.season_number
          AND sr.tmdb_series_id IS NOT DISTINCT FROM w.tmdb_series_id
        WHERE w.user_id=viewer AND (allowed IS NULL OR s.library_id=ANY(allowed))
          AND (w.ending_file_id IS NULL OR w.ending_file_id=w.file_id)
          AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
    ), ranked AS (
        SELECT c.*,max(c.last_watched) FILTER (WHERE c.ordinary AND c.is_completed) OVER (
            PARTITION BY c.series_id ORDER BY c.season_number DESC,c.episode_number DESC
            GROUPS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
        ) AS finished_at
        FROM stops c
    )
    SELECT h.library_id,h.series_id,h.episode_id,h.file_id,h.season_number,h.episode_number,
           h.discovered_at,h.position,h.duration,h.last_watched,h.is_completed,h.mapped,h.profiled,
           coalesce(h.ordinary AND NOT h.is_completed AND h.near_end AND h.finished_at>h.last_watched,false),h.watch_key
    FROM ranked h
$$;

-- A later start, an older finish or a special never buries a bookmark.
-- A custom profile may have a different order or optional items.
CREATE FUNCTION ferrex.displaced_episodes(viewer uuid, allowed uuid[], only_series bigint, exact_series uuid DEFAULT NULL)
RETURNS TABLE(series_id uuid,season_number smallint,episode_number smallint,stopped_at bigint)
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT h.series_id,h.season_number,h.episode_number,h.last_watched
    FROM ferrex.ranked_episode_history($1,$2,ARRAY(
        SELECT s.id FROM ferrex.series s
        WHERE ($3 IS NULL OR s.tmdb_id=$3) AND ($4 IS NULL OR s.id=$4)
          AND ($2 IS NULL OR s.library_id=ANY($2))
    )) h
    WHERE h.displaced
$$;

-- One target decision for the indexed Home window, Continue Watching and
-- individual library rows. Do not re-run the history join for every series
-- or look for a new episode when an available stop already won.
CREATE FUNCTION ferrex.continue_episodes(
    viewer uuid, allowed uuid[], min_position real, min_ratio real, min_remaining real, completion real
)
RETURNS TABLE(
    library_id uuid, series_id uuid, episode_id uuid, is_resume boolean,
    elapsed real, runtime real, season_number smallint, episode_number smallint, last_watched bigint
)
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    -- A reviewed link can mark another cut watched. Only a direct
    -- observation can retire its Resume point or displace a prior stop.
    WITH linked AS MATERIALIZED (
        SELECT canonical_media_key,is_watched
        FROM ferrex.shared_ordinary_completions WHERE owner_id=viewer
    ), history AS MATERIALIZED (
        SELECT h.*,coalesce(g.is_watched,h.is_completed) AS watched,
               NOT h.is_completed AND NOT h.displaced AND ferrex.can_resume_watch(
                   h.elapsed,h.runtime,h.mapped,min_position,min_ratio,min_remaining,completion
               ) AS resumable,
               NOT h.mapped AND h.runtime>0 AND h.runtime<'Infinity'::real
                   AND h.elapsed<'Infinity'::real AND h.elapsed/nullif(h.runtime,0)>=completion AS at_end
        FROM ferrex.ranked_episode_history(viewer,allowed,NULL) h
        LEFT JOIN linked g ON g.canonical_media_key=h.watch_key
    ), visible AS (
        -- Completed episodes still contribute to activity if their file
        -- disappeared. Only an available, authorized stop can win Resume.
        SELECT h.*,CASE WHEN h.resumable THEN EXISTS (
            SELECT FROM ferrex.media_files f
            WHERE f.id=h.file_id AND f.library_id=h.library_id
              AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
              AND (f.media_id=h.episode_id OR EXISTS (SELECT FROM ferrex.episode_file_memberships m
                    WHERE m.file_id=f.id AND m.episode_id=h.episode_id))
        ) ELSE false END AS playable
        FROM history h
        WHERE NOT h.displaced AND (h.watched OR h.at_end OR h.resumable)
    ), activity AS MATERIALIZED (
        SELECT DISTINCT ON (v.series_id) v.library_id,v.series_id,v.episode_id,
               v.elapsed,v.runtime,v.season_number,v.episode_number,v.playable,v.profiled,
               bool_or(v.watched) OVER by_series AS has_completed,
               max(v.last_watched) OVER by_series AS active_at
        FROM visible v
        WINDOW by_series AS (PARTITION BY v.series_id)
        ORDER BY v.series_id,v.playable DESC,v.last_watched DESC,v.discovered_at,v.episode_id
    ), next_up AS (
        SELECT DISTINCT ON (e.series_id) e.series_id,e.id AS episode_id,
               e.season_number,e.episode_number,a.library_id,a.active_at
        FROM activity a
        JOIN ferrex.series s ON s.id=a.series_id AND s.library_id=a.library_id
        JOIN ferrex.episode_references e ON e.series_id=s.id AND e.tmdb_series_id IS NOT DISTINCT FROM s.tmdb_id
        JOIN ferrex.season_references sr ON sr.id=e.season_id AND sr.series_id=s.id
          AND sr.library_id=a.library_id AND sr.season_number=e.season_number
          AND sr.tmdb_series_id IS NOT DISTINCT FROM e.tmdb_series_id
        JOIN ferrex.media_files f ON f.id=e.file_id AND f.library_id=a.library_id
          AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
          AND (f.media_id=e.id OR EXISTS (SELECT FROM ferrex.episode_file_memberships m
                WHERE m.file_id=f.id AND m.episode_id=e.id))
        LEFT JOIN LATERAL (
            SELECT r.priority,r.included FROM ferrex.profile_ranks(viewer) r
            WHERE r.id=e.id AND a.profiled LIMIT 1
        ) ranked ON true
        LEFT JOIN linked g ON g.canonical_media_key=ferrex.episode_watch_key(
            e.tmdb_series_id,s.local_watch_id,e.season_number,e.episode_number)
        WHERE NOT a.playable AND a.has_completed AND coalesce(ranked.included,e.season_number>0)
          -- A linked episode may have no local playback record at all.
          AND NOT coalesce(g.is_watched,false)
          -- Both branches of episode_resume_history take a non-null UUID.
          -- Build one exclusion set, without a correlated history scan.
          AND e.id NOT IN (SELECT h.episode_id FROM history h WHERE h.watched OR h.displaced)
        ORDER BY e.series_id,ranked.priority NULLS LAST,e.season_number,e.episode_number,e.discovered_at,e.id
    )
    SELECT a.library_id,a.series_id,a.episode_id,true,a.elapsed,a.runtime,
           a.season_number,a.episode_number,a.active_at
    FROM activity a WHERE a.playable
    UNION ALL
    SELECT n.library_id,n.series_id,n.episode_id,false,0::real,0::real,n.season_number,n.episode_number,n.active_at
    FROM next_up n
$$;
-- A cached Continue window may use the previous ranking.
UPDATE catalog_index_watch_sequence SET sequence=sequence+1;

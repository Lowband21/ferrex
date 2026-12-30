-- A review can equate watched status without moving events, putting
-- another cut's bookmark on a timeline, or rebinding a channel session.
-- Rows are flat. The only destination is one TMDB movie or aired episode.
CREATE TABLE ferrex.reviewed_watch_links(
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    subject_id uuid NOT NULL,
    item_id uuid NOT NULL,
    source_key text PRIMARY KEY,
    target_key text NOT NULL,
    episode_id bigint,
    cut_key text,
    additional uuid[] NOT NULL DEFAULT '{}',
    CHECK(cardinality(additional)<=99 AND NOT item_id=ANY(additional)),
    CHECK(cut_key IS NOT NULL OR cardinality(additional)=0),
    CHECK(cut_key IS NULL OR (starts_with(source_key,'mixed:') AND episode_id IS NOT NULL)),
    UNIQUE(library_id,cut_key),
    label text NOT NULL CHECK(length(label) BETWEEN 1 AND 1024),
    destination text NOT NULL CHECK(length(destination) BETWEEN 1 AND 1024),
    reviewed_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    reviewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(library_id,item_id),
    CHECK (source_key='mixed:' || item_id::text OR
           source_key ~ '^v1:local:(movie:[1-9][0-9]*|episode:[1-9][0-9]*:[0-9]+:[0-9]+)$'),
    CHECK ((target_key ~ '^v1:tmdb:movie:[1-9][0-9]*$' AND episode_id IS NULL)
       OR (target_key ~ '^v1:tmdb:episode:[1-9][0-9]*:[0-9]+:[1-9][0-9]*$' AND episode_id IS NOT NULL AND episode_id>0))
);
-- A set of previously confirmed alternate cuts already shares a watched
-- mark. Include the exact set in one preview, including every bookmark.
CREATE VIEW ferrex.reviewed_watch_versions AS
SELECT l.library_id,l.subject_id,l.item_id AS primary_item,c.item_id,l.target_key,l.cut_key,
       CASE WHEN c.item_id=l.item_id THEN l.source_key ELSE 'mixed:'||c.item_id::text END AS source_key
  FROM ferrex.reviewed_watch_links l CROSS JOIN LATERAL unnest(array_prepend(l.item_id,l.additional)) c(item_id);
CREATE INDEX reviewed_watch_target ON ferrex.reviewed_watch_links(target_key);
CREATE INDEX reviewed_watch_subject ON ferrex.reviewed_watch_links(library_id,subject_id);

-- Each reviewer has one live preview per library. Only an opaque random
-- identifier leaves the server. The plan contains no viewer identities.
CREATE TABLE ferrex.watch_link_previews(
    reviewer uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    ticket uuid UNIQUE NOT NULL,
    expires timestamptz NOT NULL,
    plan jsonb NOT NULL,
    PRIMARY KEY(reviewer,library_id)
);

CREATE INDEX IF NOT EXISTS watch_contributions_by_title
    ON ferrex.watch_events(canonical_media_key,owner_id,event_order);
ALTER TABLE ferrex.catalog_history ADD COLUMN video_completed_at timestamptz;
CREATE INDEX IF NOT EXISTS catalog_history_by_title
    ON ferrex.catalog_history(library_id,item_id,account_id) WHERE finished;

-- Expand one hop only. A source may have exactly one target. After a split,
-- include the newly independent keys so their own history appears again.
CREATE FUNCTION ferrex.watch_group_members(roots text[])
RETURNS TABLE(group_key text, member text, library_id uuid, item_id uuid)
LANGUAGE sql STABLE AS $$
    SELECT DISTINCT root,root,NULL::uuid,NULL::uuid FROM unnest(roots) r(root)
       WHERE starts_with(root,'v1:')
    UNION ALL
    SELECT target_key,source_key,library_id,item_id FROM ferrex.reviewed_watch_versions
       WHERE target_key=ANY(roots)
$$;

-- Project from evidence on every change. A paired offline retry, or a bulk
-- command covering two versions, contributes once. Baselines give a floor
-- of one. Later explicit unwatched marks supersede older completions.
CREATE FUNCTION ferrex.refresh_watch_groups(roots text[],viewer uuid)
RETURNS void LANGUAGE plpgsql AS $body$
BEGIN
    IF coalesce(cardinality(roots),0)=0 THEN RETURN; END IF;
    WITH members AS MATERIALIZED (SELECT * FROM ferrex.watch_group_members(roots)),
    events AS (
        SELECT m.group_key,e.owner_id,e.created_at AS at,e.event_order AS seq,e.event_id,
               e.status_contribution AS status,e.kind='baseline' AS baseline,
               e.count_contribution AS points,e.command_id AS command
          FROM members m JOIN ferrex.watch_events e ON e.canonical_media_key=m.member
         WHERE e.undone_by IS NULL AND (viewer IS NULL OR e.owner_id=viewer)
        UNION ALL
        SELECT m.group_key,h.account_id,coalesce(h.video_completed_at,h.last_play),0::bigint,NULL::uuid,
               true,false,1::smallint,NULL::uuid
          FROM members m JOIN ferrex.catalog_history h
            ON h.library_id=m.library_id AND h.item_id=m.item_id AND h.finished
         WHERE starts_with(m.member,'mixed:') AND (viewer IS NULL OR h.account_id=viewer)
    ), totals AS (
        SELECT group_key,owner_id,
          count(*) FILTER(WHERE points=1 AND NOT baseline AND command IS NULL)
          + count(DISTINCT command) FILTER(WHERE points=1 AND NOT baseline)
          + (bool_or(baseline AND points=1))::int AS completions,
          max((extract(epoch FROM at)*1000)::bigint) FILTER(WHERE points=1) AS last_completion
        FROM events GROUP BY group_key,owner_id
    ), clocks AS (
        -- Within the ordinary ledger event order wins even when an older
        -- transaction began first. A catalog session has its own clock.
        SELECT DISTINCT ON (group_key,owner_id,(seq>0)) *
          FROM events WHERE status IS NOT NULL
         ORDER BY group_key,owner_id,(seq>0),seq DESC,at DESC
    ), latest AS (
        SELECT DISTINCT ON (group_key,owner_id) group_key,owner_id,status,event_id
          FROM clocks
         ORDER BY group_key,owner_id,at DESC,seq DESC
    ), affected AS (
        SELECT group_key,owner_id FROM totals
        UNION
        SELECT m.group_key,g.owner_id FROM members m JOIN ferrex.user_global_watch_state g
          ON g.canonical_media_key=m.member WHERE viewer IS NULL OR g.owner_id=viewer
    )
    INSERT INTO ferrex.user_global_watch_state AS old
        (owner_id,canonical_media_key,is_watched,completion_count,revision,latest_status_event_id,last_completed_at)
    SELECT a.owner_id,m.member,coalesce(l.status,false),coalesce(t.completions,0),1,l.event_id,t.last_completion
      FROM affected a JOIN members m USING(group_key)
      LEFT JOIN totals t ON t.group_key=a.group_key AND t.owner_id=a.owner_id
      LEFT JOIN latest l ON l.group_key=a.group_key AND l.owner_id=a.owner_id
      JOIN ferrex.catalog_index_watch_sequence seq ON seq.account_id=a.owner_id AND seq.global_watch_ready
     WHERE starts_with(m.member,'v1:')
     ORDER BY a.owner_id,m.member
    ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET
       is_watched=excluded.is_watched, completion_count=excluded.completion_count,
       latest_status_event_id=excluded.latest_status_event_id,last_completed_at=excluded.last_completed_at,
       revision=old.revision+1;
END $body$;

CREATE FUNCTION ferrex.refresh_reviewed_watch(viewer uuid,changed text[])
RETURNS void LANGUAGE plpgsql AS $body$
DECLARE roots text[];
BEGIN
    SELECT array_agg(DISTINCT target_key) INTO roots
      FROM ferrex.reviewed_watch_versions
     WHERE source_key=ANY(changed) OR target_key=ANY(changed);
    IF roots IS NOT NULL THEN PERFORM ferrex.refresh_watch_groups(roots,viewer); END IF;
END $body$;

-- The same correction can be withdrawn even when a provider is unavailable.
-- Rebuild both sides from the original events, including observations made
-- while linked. This also covers library removal and administrative cleanup.
CREATE FUNCTION ferrex.after_watch_split() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    PERFORM ferrex.refresh_watch_groups(
        ARRAY(SELECT target_key FROM detached UNION SELECT source_key FROM detached),NULL);
    RETURN NULL;
END $body$;
CREATE TRIGGER watch_split AFTER DELETE ON ferrex.reviewed_watch_links
    REFERENCING OLD TABLE AS detached FOR EACH STATEMENT EXECUTE FUNCTION ferrex.after_watch_split();

-- Only explicitly merged catalog releases participate. Direct playback
-- positions, party sessions and channel cursors remain on their source.
CREATE VIEW ferrex.shared_catalog_completions AS
SELECT l.library_id,l.item_id,g.owner_id AS account_id,g.is_watched,g.completion_count
  FROM ferrex.reviewed_watch_versions l
  JOIN ferrex.user_global_watch_state g ON g.canonical_media_key=l.target_key
 WHERE starts_with(l.source_key,'mixed:');
CREATE VIEW ferrex.shared_ordinary_completions AS
SELECT g.owner_id,g.canonical_media_key,g.is_watched,g.last_completed_at,g.latest_status_event_id
  FROM (
       SELECT source_key AS member FROM ferrex.reviewed_watch_links WHERE starts_with(source_key,'v1:')
       UNION
       SELECT target_key FROM ferrex.reviewed_watch_links
  ) k JOIN ferrex.user_global_watch_state g ON g.canonical_media_key=k.member;

-- Serialize catalog video writes with the same per-viewer barrier used by
-- ordinary playback. A completion is recorded once per playback session.
CREATE FUNCTION ferrex.serialize_video_bookmark() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF EXISTS (SELECT FROM ferrex.libraries
               WHERE id=NEW.library_id AND library_type='mixed_video') THEN
        -- A waiting repeatable-read confirmation can predate this save.
        -- A lock by itself would let it read stale bookmarks after waiting.
        -- Write a new row version without invalidating ordinary video indexes.
        UPDATE ferrex.catalog_index_watch_sequence SET sequence=sequence
         WHERE account_id=NEW.account_id;
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER serialize_video_bookmark BEFORE INSERT OR UPDATE ON ferrex.catalog_positions
    FOR EACH ROW EXECUTE FUNCTION ferrex.serialize_video_bookmark();

CREATE FUNCTION ferrex.video_completion_clock() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF NOT EXISTS(SELECT FROM ferrex.libraries WHERE id=NEW.library_id AND library_type='mixed_video') THEN
        RETURN NEW;
    ELSIF TG_OP='UPDATE' AND OLD.finished THEN
        NEW.video_completed_at=coalesce(OLD.video_completed_at,OLD.last_play);
    ELSE
        UPDATE ferrex.catalog_index_watch_sequence SET sequence=sequence WHERE account_id=NEW.account_id;
        NEW.video_completed_at=NEW.last_play;
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER catalog_video_clock BEFORE INSERT OR UPDATE OF finished ON ferrex.catalog_history
    FOR EACH ROW WHEN (NEW.finished) EXECUTE FUNCTION ferrex.video_completion_clock();

CREATE FUNCTION ferrex.project_catalog_completion() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_OP='INSERT' OR NOT OLD.finished THEN
        PERFORM ferrex.refresh_reviewed_watch(NEW.account_id,ARRAY['mixed:' || NEW.item_id::text]);
    END IF;
    RETURN NULL;
END $body$;
CREATE TRIGGER project_catalog_completion AFTER INSERT OR UPDATE OF finished ON ferrex.catalog_history
    FOR EACH ROW WHEN (NEW.video_completed_at IS NOT NULL)
    EXECUTE FUNCTION ferrex.project_catalog_completion();

CREATE VIEW ferrex.ordinary_watch_titles AS
SELECT r.library_id,r.id AS media_uuid,r.file_id,
       ferrex.film_watch_key(r.tmdb_id,r.local_watch_id) AS watch_key
  FROM ferrex.movie_references r
UNION ALL
SELECT s.library_id,e.id,e.file_id,
       ferrex.episode_watch_key(e.tmdb_series_id,s.local_watch_id,e.season_number,e.episode_number)
  FROM ferrex.episode_references e JOIN ferrex.series s ON s.id=e.series_id;

CREATE VIEW ferrex.shared_watch_titles AS
SELECT w.library_id,w.media_uuid,w.file_id,g.owner_id,g.is_watched,
       CASE WHEN split_part(w.watch_key,':',3)='movie' THEN 0 ELSE 3 END::smallint AS media_type,
       coalesce(g.last_completed_at,(extract(epoch FROM e.created_at)*1000)::bigint,0::bigint) AS completed_at
  FROM ferrex.shared_ordinary_completions g
  JOIN ferrex.ordinary_watch_titles w ON w.watch_key=g.canonical_media_key
  LEFT JOIN ferrex.watch_events e ON e.owner_id=g.owner_id AND e.event_id=g.latest_status_event_id;

CREATE VIEW ferrex.completed_watch_titles AS
SELECT c.user_id,c.media_uuid,c.media_type,c.completed_at FROM ferrex.user_completed_media c
 WHERE NOT EXISTS(SELECT FROM ferrex.shared_watch_titles g
                   WHERE g.owner_id=c.user_id AND c.media_uuid IN (g.media_uuid,g.file_id))
UNION ALL
SELECT g.owner_id,g.media_uuid,g.media_type,g.completed_at FROM ferrex.shared_watch_titles g WHERE g.is_watched;

-- Older series, channels and search readers use episode coordinates.
-- Their observed positions stay intact even with a different watched mark.
CREATE VIEW ferrex.visible_episode_state AS
WITH marks AS (
    SELECT g.owner_id AS user_id,split_part(g.canonical_media_key,':',4)::bigint AS tmdb_series_id,
        split_part(g.canonical_media_key,':',5)::smallint AS season_number,
        split_part(g.canonical_media_key,':',6)::smallint AS episode_number,
        g.is_watched,g.last_completed_at
    FROM ferrex.shared_ordinary_completions g
    WHERE starts_with(g.canonical_media_key,'v1:tmdb:episode:')
)
SELECT user_id,tmdb_series_id,season_number,episode_number,
       coalesce(e.position,0::real) AS position,coalesce(e.duration,0::real) AS duration,
       greatest(e.last_watched,g.last_completed_at,0::bigint) AS last_watched,
       coalesce(g.is_watched,e.is_completed,false) AS is_completed,e.last_media_uuid
  FROM ferrex.user_episode_state e FULL JOIN marks g USING(user_id,tmdb_series_id,season_number,episode_number)
 WHERE e.user_id IS NOT NULL OR g.is_watched;

CREATE OR REPLACE FUNCTION ferrex.catalog_channel_series(
    account uuid, parents uuid[], libraries uuid[], maximum integer
)
RETURNS TABLE(parent uuid,media uuid,kind text)
LANGUAGE sql STABLE AS $$
    SELECT s.id,c.id,c.kind
      FROM ferrex.catalog_collection_media s
      LEFT JOIN ferrex.catalog_viewers pref ON pref.account_id=account
           AND pref.library_id=s.library_id AND pref.item_id=s.item_id
      JOIN ferrex.catalog_play_order o ON o.library_id=s.library_id AND o.parent_id=s.item_id
           AND o.scheme=CASE WHEN pref.watch_order IS NOT NULL AND EXISTS (
               SELECT FROM ferrex.catalog_placements p WHERE p.library_id=s.library_id
                  AND p.parent_id=s.item_id AND p.scheme=pref.watch_order
           ) THEN pref.watch_order ELSE 'story' END
      JOIN ferrex.catalog_collection_media c ON c.library_id=o.library_id AND c.item_id=o.child_id
           AND c.kind IN ('movie','episode') AND c.enabled
      JOIN ferrex.catalog_entries e ON e.library_id=c.library_id AND e.id=c.item_id AND e.available
      LEFT JOIN ferrex.catalog_viewers seen ON seen.account_id=account AND seen.library_id=c.library_id AND seen.item_id=c.item_id
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=c.library_id AND n.item_id=c.item_id
     WHERE s.id=ANY(parents) AND s.enabled AND s.library_id=ANY(libraries) AND s.kind='series'
       AND ferrex.content_account_can_read_library(account,s.library_id)
       AND NOT coalesce((SELECT w.is_watched FROM ferrex.shared_catalog_completions w
                       WHERE w.account_id=account AND w.library_id=c.library_id AND w.item_id=c.item_id),
          seen.finished OR seen.plays>0 OR EXISTS (
            SELECT FROM ferrex.catalog_media_notes peer JOIN ferrex.catalog_viewers v
                ON v.library_id=peer.library_id AND v.item_id=peer.item_id
             WHERE c.kind='episode' AND peer.item_id<>c.item_id AND v.account_id=account AND (v.finished OR v.plays>0)
               AND peer.library_id=c.library_id AND peer.notes#>>'{anime,episode_key}'=n.notes#>>'{anime,episode_key}'
          ),false)
     ORDER BY s.id,(coalesce(seen.position_ms,0)>0) DESC,o.position,c.id
     LIMIT greatest(maximum,0)
$$;

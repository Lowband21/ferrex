-- $1 account, $2 permitted libraries, $3 series UUID, $4 season UUID,
-- $5 requested movie UUIDs, $6 requested episode UUIDs.
-- The same playable episode predicate is used by the series status reader.
WITH selected_series AS (
    SELECT id,tmdb_id FROM series WHERE id=$3 AND library_id=ANY($2)
), selected_season AS (
    SELECT sr.series_id,sr.tmdb_series_id, sr.season_number FROM season_references sr
    JOIN series s ON s.id=sr.series_id AND s.library_id=sr.library_id
    WHERE sr.id=$4 AND sr.library_id=ANY($2)
), episodes AS (
    SELECT er.id, er.file_id, er.series_id, er.tmdb_series_id provider_id, er.season_number season,
           er.episode_number episode, f.is_available, f.library_id,
           ferrex.episode_watch_key(er.tmdb_series_id,s.local_watch_id,er.season_number,er.episode_number) canonical_key
    FROM episode_references er JOIN series s ON s.id=er.series_id
    JOIN media_files f ON f.id=er.file_id
    WHERE s.library_id=ANY($2) AND f.library_id=s.library_id
      AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=er.id)) AND f.media_type='episode'
      AND ((er.tmdb_series_id=s.tmdb_id AND er.tmdb_series_id>0)
        OR (s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL AND er.tmdb_series_id IS NULL))
      AND er.season_number>=0 AND er.episode_number>=0
), candidates AS (
    SELECT e.id, 'episode'::text kind, e.provider_id, e.season, e.episode, e.canonical_key
    FROM episodes e WHERE e.is_available AND (
        ($3::uuid IS NOT NULL AND EXISTS (SELECT 1 FROM selected_series a
            WHERE a.tmdb_id=e.provider_id OR (a.tmdb_id IS NULL AND a.id=e.series_id)) AND e.season>0)
        OR ($4::uuid IS NOT NULL AND EXISTS (SELECT 1 FROM selected_season a
            WHERE a.season_number=e.season AND (a.tmdb_series_id=e.provider_id
                OR (a.tmdb_series_id IS NULL AND a.series_id=e.series_id))))
        OR e.id=ANY($6)
    )
    UNION ALL
    SELECT mr.id,'movie',mr.tmdb_id,0::smallint,0::smallint,ferrex.film_watch_key(mr.tmdb_id,mr.local_watch_id)
    FROM movie_references mr
    WHERE mr.library_id=ANY($2) AND (mr.tmdb_id>0 OR (mr.tmdb_id IS NULL AND mr.local_watch_id>0)) AND mr.id=ANY($5)
      AND EXISTS(SELECT 1 FROM media_files f WHERE f.media_id=mr.id AND f.library_id=mr.library_id AND f.media_type='movie' AND f.is_available)
), targets AS (
    SELECT DISTINCT ON(canonical_key) * FROM candidates ORDER BY canonical_key,id
), aliases AS (
    SELECT t.canonical_key, e.id alias FROM targets t JOIN episodes e USING(canonical_key)
    UNION SELECT t.canonical_key, f.id FROM targets t JOIN episodes e USING(canonical_key)
        JOIN media_files f ON f.media_id=e.id AND f.library_id=e.library_id AND f.media_type='episode'
    UNION SELECT t.canonical_key,mr.id FROM targets t JOIN movie_references mr ON t.kind='movie' AND (mr.tmdb_id=t.provider_id OR (t.provider_id IS NULL AND mr.id=t.id)) AND mr.library_id=ANY($2)
    UNION SELECT t.canonical_key,f.id FROM targets t JOIN movie_references mr ON t.kind='movie' AND (mr.tmdb_id=t.provider_id OR (t.provider_id IS NULL AND mr.id=t.id)) AND mr.library_id=ANY($2)
        JOIN media_files f ON f.media_id=mr.id AND f.library_id=mr.library_id AND f.media_type='movie'
), resolved AS (
    SELECT t.*,ARRAY(SELECT a.alias FROM aliases a WHERE a.canonical_key=t.canonical_key ORDER BY a.alias) cleanup_ids,
           COALESCE((SELECT x.is_watched FROM ferrex.shared_ordinary_completions x WHERE x.owner_id=$1 AND x.canonical_media_key=t.canonical_key),
                     COALESCE(w.is_completed,false) OR EXISTS(SELECT 1 FROM user_completed_media c JOIN aliases a ON a.alias=c.media_uuid WHERE c.user_id=$1 AND a.canonical_key=t.canonical_key)) watched,
           EXISTS(SELECT 1 FROM user_watch_progress p JOIN aliases a ON a.alias=p.media_uuid WHERE p.user_id=$1 AND a.canonical_key=t.canonical_key)
             OR w.user_id IS NOT NULL OR COALESCE(g.is_watched,false)
             -- A channel can leave only a direct bookmark. An explicit
             -- reset still needs to count that title in the preview.
             OR (t.kind='movie' AND EXISTS (
                 SELECT FROM user_resume_movies r JOIN aliases a ON a.alias=r.media_uuid
                 WHERE r.user_id=$1 AND a.canonical_key=t.canonical_key))
             OR (t.kind='episode' AND t.provider_id IS NULL AND EXISTS (
                 SELECT FROM user_resume_local_episodes r JOIN aliases a ON a.alias=r.episode_id
                 WHERE r.user_id=$1 AND a.canonical_key=t.canonical_key))
             OR (t.kind='episode' AND EXISTS (
                 SELECT FROM user_resume_episodes r
                 WHERE r.user_id=$1 AND r.tmdb_series_id=t.provider_id
                   AND r.season_number=t.season AND r.episode_number=t.episode)) has_state,
           COALESCE(g.is_watched,false) global_watched
    FROM targets t
    LEFT JOIN user_episode_state w ON t.kind='episode' AND w.user_id=$1 AND w.tmdb_series_id=t.provider_id AND w.season_number=t.season AND w.episode_number=t.episode
    LEFT JOIN user_global_watch_state g ON g.owner_id=$1 AND g.canonical_media_key=t.canonical_key
)
SELECT id AS "id!",kind AS "kind!",provider_id AS "provider_id?",season AS "season!",episode AS "episode!",
    canonical_key AS "canonical_key!",cleanup_ids AS "cleanup_ids!",watched AS "watched!",has_state AS "has_state!",global_watched AS "global_watched!"
FROM resolved ORDER BY canonical_key

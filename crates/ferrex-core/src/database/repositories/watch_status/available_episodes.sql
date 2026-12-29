-- Resolve both projections once, within this series. Joining an unscoped
-- union here can make the planner rescan every bookmark for every episode.
WITH displaced AS MATERIALIZED (
    SELECT * FROM ferrex.displaced_episodes($1,$3,$2,$4)
), local_stops AS MATERIALIZED (
    SELECT episode_id,position,duration,last_watched,is_completed,ending_file_id,ending_source_revision
    FROM ferrex.local_episode_progress WHERE user_id=$1 AND series_id=$4
)
SELECT id AS "id!",tmdb_series_id AS "tmdb_series_id?",season_number AS "season_number!",episode_number AS "episode_number!",
       position AS "position!",duration AS "duration!",is_completed AS "is_completed!", finished_here AS "finished_here!",
       included AS "included!",mapped AS "mapped!",displaced AS "displaced!",
       last_watched AS "last_watched!"
  FROM (
    SELECT DISTINCT ON (er.season_number,er.episode_number)
           er.id,er.tmdb_series_id,er.season_number,er.episode_number,ranked.priority,
           coalesce(ranked.included,er.season_number>0) AS included,
           coalesce(w.position,lp.position,0)::real AS position,coalesce(w.duration,lp.duration,0)::real AS duration,
           coalesce(shared.is_watched,w.is_completed,lp.is_completed,false) AS is_completed,
           coalesce(w.is_completed,lp.is_completed,false) AS finished_here,
           coalesce(w.ending_file_id,lp.ending_file_id) IS NOT NULL AS mapped,
           d.series_id IS NOT NULL AS displaced,
           coalesce(w.last_watched,lp.last_watched,0) AS last_watched
      FROM episode_references er
      JOIN series s ON s.id=er.series_id
      JOIN media_files f ON f.id=er.file_id
      LEFT JOIN user_episode_state w ON w.user_id=$1 AND w.tmdb_series_id=er.tmdb_series_id
        AND w.season_number=er.season_number AND w.episode_number=er.episode_number
        AND (w.ending_file_id IS NULL OR w.ending_file_id=er.file_id)
        AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
      LEFT JOIN local_stops lp ON lp.episode_id=er.id
        AND (lp.ending_file_id IS NULL OR lp.ending_file_id=er.file_id)
        AND ferrex.watch_source_current(lp.ending_file_id,lp.ending_source_revision)
      -- Use the two indexed sides of a review link for this one series.
      -- A generic detail plan can otherwise rebuild all distinct link keys
      -- once per episode. Ordinary episode keys use the v1 namespace.
      LEFT JOIN ferrex.user_global_watch_state shared ON shared.owner_id=$1
        AND shared.canonical_media_key=ferrex.episode_watch_key(er.tmdb_series_id,s.local_watch_id,er.season_number,er.episode_number)
        AND EXISTS (SELECT FROM ferrex.reviewed_watch_links link
                    WHERE link.source_key=shared.canonical_media_key OR link.target_key=shared.canonical_media_key)
      LEFT JOIN displaced d ON d.series_id=er.series_id
        AND d.season_number=er.season_number AND d.episode_number=er.episode_number
        AND d.stopped_at=coalesce(w.last_watched,lp.last_watched)
      LEFT JOIN ferrex.profile_ranks($1) ranked ON ranked.id=er.id
     WHERE (($4::uuid IS NULL AND s.tmdb_id=$2 AND s.tmdb_id>0)
         OR (s.id=$4 AND (s.tmdb_id>0 OR s.local_watch_id>0)))
       AND s.library_id=ANY($3::uuid[]) AND f.library_id=s.library_id
       AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m
             WHERE m.file_id=f.id AND m.episode_id=er.id))
       AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
       AND er.tmdb_series_id IS NOT DISTINCT FROM s.tmdb_id AND er.season_number>=0 AND er.episode_number>=0
     ORDER BY er.season_number,er.episode_number,coalesce(w.ending_file_id,lp.ending_file_id) NULLS LAST,ranked.priority NULLS LAST,er.id
  ) chosen
 ORDER BY priority NULLS LAST,season_number,episode_number,id

-- Keep the remote on the same ordered sequence as the source viewer.
-- Two libraries may carry the same provider show in different orders.
-- A profile follows its own placements. A regular show retains its usual
-- aired-order search across the viewer's available copies.
WITH current_episode AS (
    SELECT c.series_id,r.id IS NOT NULL AS profiled,
           coalesce(r.priority,1e12::numeric) AS priority
      FROM episode_references c
      LEFT JOIN ferrex.profile_ranks($5) r ON r.id=c.id
     WHERE c.id=$6 AND (($7::boolean AND c.tmdb_series_id IS NULL)
            OR (NOT $7 AND c.tmdb_series_id=$1))
)
SELECT e.id AS "id!",e.season_number AS "season_number!",e.episode_number AS "episode_number!"
  FROM episode_references e
  CROSS JOIN current_episode src
  JOIN series s ON s.id=e.series_id AND s.tmdb_id IS NOT DISTINCT FROM e.tmdb_series_id
  JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id
  LEFT JOIN ferrex.profile_ranks($5) ranked ON src.profiled AND ranked.id=e.id
 WHERE ((NOT $7 AND e.tmdb_series_id=$1)
        OR ($7 AND e.tmdb_series_id IS NULL AND s.local_watch_id=$1 AND e.series_id=src.series_id))
   AND s.library_id=ANY($4::uuid[])
   AND (NOT src.profiled OR e.series_id=src.series_id)
   AND (e.season_number,e.episode_number) <> ($2::smallint,$3::smallint)
   AND (coalesce(ranked.priority,1e12::numeric),e.season_number,e.episode_number)
         > (src.priority,$2,$3)
   AND coalesce(ranked.included,true)
   AND (f.media_id=e.id OR EXISTS (SELECT 1 FROM episode_file_memberships m
             WHERE m.file_id=f.id AND m.episode_id=e.id))
   AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
 ORDER BY ranked.priority NULLS LAST,e.season_number,e.episode_number,e.id LIMIT 1

-- Keep the selection tied to the exact library and viewer, including
-- optional specials. Missing media remains in aired order as a stop.
WITH parent AS (
    SELECT s.id
      FROM ferrex.series s
      JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled AND l.library_type='tvshows'
     WHERE s.library_id=$2 AND (
        ($3='series' AND s.id=$4)
        OR ($3='season' AND EXISTS (SELECT FROM ferrex.season_references r
             WHERE r.library_id=$2 AND r.series_id=s.id AND r.id=$4))
        OR ($3='episode' AND EXISTS (SELECT FROM ferrex.episode_references a
             WHERE a.series_id=s.id AND a.id=$4)))
)
SELECT e.id AS "episode!",e.file_id AS "file?", e.season_id AS "season!",
       e.season_number AS "season_number!",e.episode_number AS "number!",
       COALESCE(r.included,e.season_number>0 OR ($3='season' AND e.season_id=$4)) AS "included!",
       (r.priority IS NULL) AS "aired!",
       (f.id IS NOT NULL) AS "playable!"
  FROM ferrex.episode_references e
  JOIN parent s ON e.series_id=s.id
  JOIN ferrex.season_references sr ON sr.series_id=s.id AND sr.id=e.season_id AND sr.library_id=$2
  LEFT JOIN ferrex.profile_ranks($1) r ON r.id=e.id
  LEFT JOIN ferrex.media_files f ON f.id=e.file_id AND f.library_id=$2
       AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
       AND (f.media_id=e.id OR EXISTS (SELECT 1 FROM ferrex.episode_file_memberships m
                                       WHERE m.file_id=f.id AND m.episode_id=e.id))
 ORDER BY r.priority NULLS LAST,e.season_number,e.episode_number,e.id
 LIMIT 32769

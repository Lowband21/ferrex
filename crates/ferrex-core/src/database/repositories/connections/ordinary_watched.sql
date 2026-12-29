-- This legacy branch is used only before an account has switched to global
-- badge projection. A series is complete when all its available episodes are.
WITH completed AS MATERIALIZED (
    SELECT DISTINCT coalesce(f.media_id,c.media_uuid) id,c.media_type
    FROM user_completed_media c LEFT JOIN media_files f ON f.id=c.media_uuid
        AND f.library_id=ANY($1::uuid[])
        AND ((c.media_type=0 AND f.media_type='movie') OR (c.media_type=3 AND f.media_type='episode'))
    WHERE c.user_id=$2
)
SELECT m.id AS "id!", false AS "series!"
FROM completed c JOIN movie_references m ON m.id=c.id WHERE c.media_type=0 AND m.library_id=ANY($1)
UNION ALL
SELECT s.id, true FROM series s JOIN episode_references e ON e.series_id=s.id
JOIN season_references r ON r.id=e.season_id AND r.series_id=s.id AND r.library_id=s.library_id
    AND r.season_number=e.season_number AND r.tmdb_series_id IS NOT DISTINCT FROM e.tmdb_series_id
        AND (e.tmdb_series_id=s.tmdb_id OR (e.tmdb_series_id IS NULL AND s.local_watch_id>0))
JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id AND f.media_type='episode'
LEFT JOIN completed c ON c.id=e.id AND c.media_type=3
WHERE s.library_id=ANY($1) AND (f.is_available AND f.tombstoned_at IS NULL OR EXISTS (
        SELECT 1 FROM episode_file_memberships x JOIN media_files a ON a.id=x.file_id
        WHERE x.episode_id=e.id AND a.library_id=s.library_id AND a.media_type='episode'
          AND a.is_available AND a.tombstoned_at IS NULL
    ))
    AND (f.media_id=e.id OR EXISTS (
        SELECT 1 FROM episode_file_memberships m
        WHERE m.file_id=e.file_id AND m.episode_id=e.id
    ))
GROUP BY s.id HAVING bool_and(c.id IS NOT NULL)
    OR EXISTS (SELECT 1 FROM completed a WHERE a.id=s.id AND a.media_type=1)

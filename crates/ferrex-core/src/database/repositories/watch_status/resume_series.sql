-- Resolve direct Resume and Next Up for the entire authorized library set.
-- Activity includes completed episodes even if the file later disappeared.
-- An actual target must still be playable in that same library.
WITH history AS MATERIALIZED (
    SELECT s.library_id, e.series_id, e.tmdb_series_id, e.id, e.file_id,
           e.season_number, e.episode_number, e.discovered_at,
           w.last_watched, coalesce(shared.is_watched,w.is_completed) AS is_completed, w.position, w.duration,
           w.duration > 0 AND w.position/nullif(w.duration,0) >= $6::real AS at_end,
           NOT w.is_completed AND w.duration > 0
               AND w.position >= $3::real
               AND w.position/nullif(w.duration,0) >= $4::real
               AND w.duration-w.position >= $5::real
               AND w.position/nullif(w.duration,0) < $6::real AS resumable
    FROM ferrex.episode_resume_history w
    JOIN episode_references e ON e.id=w.episode_id
    JOIN series s ON s.id=e.series_id
    LEFT JOIN ferrex.shared_ordinary_completions shared ON shared.owner_id=w.user_id
      AND shared.canonical_media_key=ferrex.episode_watch_key(e.tmdb_series_id,s.local_watch_id,e.season_number,e.episode_number)
    WHERE w.user_id=$1 AND s.library_id=ANY($2::uuid[])
), activity AS (
    SELECT library_id,series_id,tmdb_series_id,max(last_watched) AS last_watched,
           bool_or(is_completed) AS completed
    FROM history WHERE is_completed OR at_end OR resumable
    GROUP BY library_id,series_id,tmdb_series_id
), resume AS (
    SELECT DISTINCT ON (h.series_id,h.tmdb_series_id) h.*
    FROM history h
    JOIN media_files f ON f.id=h.file_id AND f.library_id=h.library_id
      AND f.is_available AND f.tombstoned_at IS NULL AND f.media_type='episode'
      AND (f.media_id=h.id OR EXISTS (SELECT 1 FROM episode_file_memberships m
          WHERE m.file_id=f.id AND m.episode_id=h.id))
    WHERE h.resumable
    ORDER BY h.series_id,h.tmdb_series_id,h.last_watched DESC,h.discovered_at,h.id
), targets AS (
    SELECT a.*,coalesce(r.id,n.id) AS episode_id, r.id IS NOT NULL AS is_resume,
           coalesce(r.position,0)::real AS position, coalesce(r.duration,0)::real AS duration,
           coalesce(r.season_number,n.season_number) AS season_number,
           coalesce(r.episode_number,n.episode_number) AS episode_number,
           rank() OVER (PARTITION BY a.library_id ORDER BY a.last_watched DESC) AS ranking
    FROM activity a
    LEFT JOIN resume r ON r.library_id=a.library_id AND r.series_id=a.series_id
       AND r.tmdb_series_id IS NOT DISTINCT FROM a.tmdb_series_id
    LEFT JOIN LATERAL (
        SELECT e.id,e.season_number,e.episode_number
        FROM episode_references e
        JOIN media_files f ON f.id=e.file_id AND f.library_id=a.library_id
          AND f.is_available AND f.tombstoned_at IS NULL AND f.media_type='episode'
          AND (f.media_id=e.id OR EXISTS (SELECT 1 FROM episode_file_memberships m
              WHERE m.file_id=f.id AND m.episode_id=e.id))
        LEFT JOIN ferrex.profile_ranks($1) ranked ON ranked.id=e.id
        WHERE r.id IS NULL AND a.completed AND e.series_id=a.series_id
          AND e.tmdb_series_id IS NOT DISTINCT FROM a.tmdb_series_id AND coalesce(ranked.included,e.season_number>0)
          AND NOT coalesce((SELECT g.is_watched FROM ferrex.shared_watch_titles g WHERE g.owner_id=$1 AND g.media_uuid=e.id),
              EXISTS (SELECT 1 FROM ferrex.episode_resume_history w WHERE w.user_id=$1
              AND w.episode_id=e.id AND w.is_completed))
        ORDER BY ranked.priority NULLS LAST,e.season_number,e.episode_number,e.discovered_at,e.id
        LIMIT 1
    ) n ON true
    WHERE r.id IS NOT NULL OR n.id IS NOT NULL
)
SELECT t.series_id AS "series_id!", t.library_id AS "library_id!",
       t.episode_id AS "episode_id!",
       t.is_resume AS "is_resume!", t.position AS "position!", t.duration AS "duration!",
       t.season_number AS "season_number!", t.episode_number AS "episode_number!",
       t.last_watched AS "last_watched!", coalesce(m.name,s.title) AS "title!",
       m.primary_poster_image_id AS "poster_iid?"
FROM targets t
JOIN series s ON s.id=t.series_id
LEFT JOIN series_metadata m ON m.series_id=s.id
-- Include ties at the boundary. Rust applies the same title and ID comparison
-- to library rows regardless of the database's locale.
WHERE t.ranking <= $7::bigint

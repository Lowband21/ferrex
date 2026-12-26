-- The player and the replay must agree on a single cut. Shared episode
-- files without boundaries cannot be used for a replay.
SELECT f.id AS "file!", f.library_id AS "library!", f.media_id AS "item!",
       (f.media_type = 'movie') AS "is_movie!",
       f.file_path AS "path!", e.series_id AS "series?",
       e.season_number AS "season?", e.episode_number AS "episode?",
       coalesce(e.tmdb_series_id, m.tmdb_id) AS "external_id?",
       -- Do not reopen a previously indexed or purged track as a fallback.
       EXISTS (SELECT FROM transcript_sources t WHERE t.media_file_id = f.id) AS "indexed!",
       v.generation AS "generation?"
FROM media_files f
JOIN account_content_policies p ON p.account_id = $1 AND p.revision = $2
JOIN users u ON u.id = p.account_id AND u.is_active
JOIN content_access_server a ON a.server_id = $3 AND a.corpus_revision = $4
LEFT JOIN story_viewers v ON v.account_id = p.account_id
LEFT JOIN episode_references e ON f.media_type = 'episode' AND e.id = f.media_id
    AND (e.file_id = f.id OR EXISTS (
        SELECT FROM episode_file_memberships x
        WHERE x.file_id = f.id AND x.episode_id = e.id))
LEFT JOIN series s ON s.id = e.series_id AND s.library_id = f.library_id
LEFT JOIN movie_references m ON f.media_type = 'movie' AND m.id = f.media_id
    AND m.library_id = f.library_id
WHERE f.id = ANY($5::uuid[]) AND f.library_id = ANY($6::uuid[])
  AND f.is_available AND f.tombstoned_at IS NULL
  AND ferrex.content_account_can_read_library($1, f.library_id)
  AND (f.media_type = 'movie' OR (s.id IS NOT NULL
       AND NOT EXISTS (SELECT FROM episode_file_memberships x
                       WHERE x.file_id = f.id AND x.episode_id <> e.id)
       AND NOT EXISTS (SELECT FROM episode_references x
                       WHERE x.file_id = f.id AND x.id <> e.id)))

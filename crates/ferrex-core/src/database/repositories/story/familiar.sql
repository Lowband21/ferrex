-- A viewer can vouch for an episode number, not for a particular edition
-- or for the boundaries within a multi-episode file. Only admit a unique
-- available file. Re-run this check before returning any derived content.
SELECT f.id AS "file!"
FROM episode_references e
JOIN media_files f ON f.media_type = 'episode' AND f.media_id = e.id
    AND f.library_id = $2 AND f.is_available AND f.tombstoned_at IS NULL
    AND (e.file_id = f.id OR EXISTS (
        SELECT FROM episode_file_memberships x
        WHERE x.file_id = f.id AND x.episode_id = e.id))
WHERE e.series_id = $1 AND e.season_number > 0 AND e.episode_number > 0
  AND (e.season_number, e.episode_number) < ($3, $4)
  AND ferrex.content_account_can_read_library($5, $2)
  AND NOT EXISTS (SELECT FROM episode_file_memberships x
                  WHERE x.file_id = f.id AND x.episode_id <> e.id)
  AND NOT EXISTS (SELECT FROM episode_references x
                  WHERE x.file_id = f.id AND x.id <> e.id)
  AND NOT EXISTS (
      SELECT FROM (
          SELECT e.file_id
          UNION ALL SELECT file_id FROM episode_file_memberships WHERE episode_id = e.id
          UNION ALL SELECT id FROM media_files WHERE media_type = 'episode' AND media_id = e.id
      ) candidates
      JOIN media_files other ON other.id = candidates.file_id
      WHERE other.id <> f.id AND other.library_id = f.library_id
        AND other.is_available AND other.tombstoned_at IS NULL)
ORDER BY e.season_number DESC, e.episode_number DESC
LIMIT $6

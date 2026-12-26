SELECT f.id
FROM media_files f
WHERE f.library_id = ANY($2::uuid[])
  AND ferrex.content_account_can_read_library($1, f.library_id)
  AND f.is_available AND f.tombstoned_at IS NULL
  AND (
      ($4::smallint IS NULL AND f.media_type = 'movie' AND EXISTS (
          SELECT FROM movie_references m WHERE m.id = f.media_id
            AND m.library_id = f.library_id AND m.tmdb_id = $3))
      OR ($4 IS NOT NULL AND f.media_type = 'episode' AND EXISTS (
          SELECT FROM episode_references e WHERE e.id = f.media_id
            AND (e.file_id = f.id OR EXISTS (
                SELECT FROM episode_file_memberships x
                WHERE x.file_id = f.id AND x.episode_id = e.id))
            AND e.tmdb_series_id = $3
            AND e.season_number = $4 AND e.episode_number = $5))
  )
ORDER BY f.id LIMIT 3

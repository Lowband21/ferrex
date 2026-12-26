SELECT id, name, document, file_ids, revisions, duration_ms, position_ms, revision
FROM story_edits
WHERE account_id = $1
  AND ($2::uuid IS NULL OR id = $2)
  AND ($3::uuid IS NULL OR $3 = ANY(file_ids))
  AND (NOT $4::boolean OR has_links)
  -- Internal callback selection checks each contributing file separately.
  -- An unrelated, later source in a link pack must not affect today's link.
  AND ($4 OR NOT EXISTS (
      SELECT FROM unnest(file_ids) AS x(file_id)
      WHERE NOT EXISTS (
          SELECT FROM media_files f WHERE f.id = x.file_id
            AND f.is_available AND f.tombstoned_at IS NULL
            AND f.library_id = ANY($5::uuid[])
            AND ferrex.content_account_can_read_library($1, f.library_id)
      )
  ))
ORDER BY id DESC
LIMIT 32

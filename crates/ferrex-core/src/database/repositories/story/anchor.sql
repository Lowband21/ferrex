SELECT a.file_id AS "file!", a.revision AS "revision!", a.position_ms AS "position!"
FROM story_anchors a
WHERE a.account_id = $1 AND a.generation = $2 AND a.library_id = $3
  AND a.title_id = $4 AND a.is_movie = $5
  AND ferrex.content_account_can_read_library($1, $3)

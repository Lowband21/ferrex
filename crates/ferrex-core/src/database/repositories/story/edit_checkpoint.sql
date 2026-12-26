UPDATE story_edits
SET position_ms = $4, revision = revision + 1
WHERE account_id = $1 AND id = $2 AND revision = $3
  AND $4::bigint BETWEEN 0::bigint AND duration_ms
RETURNING revision

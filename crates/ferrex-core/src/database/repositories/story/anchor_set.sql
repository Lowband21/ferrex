INSERT INTO story_anchors AS old
    (account_id, generation, library_id, title_id, is_movie, file_id, revision, position_ms)
SELECT v.account_id, v.generation, f.library_id, $4, $5, f.id, $7, $8
FROM story_viewers v
JOIN media_files f ON f.id = $6 AND f.is_available AND f.tombstoned_at IS NULL
JOIN account_content_policies p ON p.account_id = v.account_id AND p.revision = $9
JOIN users u ON u.id = p.account_id AND u.is_active
JOIN content_access_server a ON a.server_id = $10 AND a.corpus_revision = $11
WHERE v.account_id = $1 AND v.generation = $2
  AND f.library_id = $3 AND f.media_id = $12
  AND ferrex.content_account_can_read_library($1, f.library_id)
ON CONFLICT (account_id, library_id, title_id, is_movie) DO UPDATE SET
    file_id = excluded.file_id, revision = excluded.revision, position_ms = excluded.position_ms
WHERE old.generation = excluded.generation

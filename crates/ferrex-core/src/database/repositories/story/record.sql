-- Serialize overlapping reports with one UPSERT. If enrollment ends,
-- the generation no longer matches and a delayed report cannot re-enroll.
INSERT INTO story_coverage AS old (account_id, generation, file_id, revision, played)
SELECT v.account_id, v.generation, f.id, $4, r.played
FROM story_viewers v
JOIN media_files f ON f.id = $3 AND f.is_available AND f.tombstoned_at IS NULL
JOIN account_content_policies p ON p.account_id = v.account_id AND p.revision = $7
JOIN users u ON u.id = p.account_id AND u.is_active
JOIN content_access_server a ON a.server_id = $8 AND a.corpus_revision = $9
CROSS JOIN (SELECT range_agg(int8range(lo, hi, '[)')) AS played
            FROM unnest($5::bigint[], $6::bigint[]) AS x(lo, hi)) r
WHERE v.account_id = $1 AND v.generation = $2
  AND f.media_id = $10 AND f.library_id = $11
  AND ferrex.content_account_can_read_library($1, f.library_id)
ON CONFLICT (account_id, file_id) DO UPDATE SET
    revision = excluded.revision,
    withheld = CASE WHEN old.revision = excluded.revision
                    THEN old.withheld - excluded.played ELSE '{}'::int8multirange END,
    played = CASE WHEN old.revision = excluded.revision
                  THEN old.played + excluded.played ELSE excluded.played END
WHERE old.generation = excluded.generation AND
    (old.revision <> excluded.revision OR
     (pg_column_size(old.played + excluded.played) <= 131072 AND
      pg_column_size(old.withheld - excluded.played) <= 131072))

-- LIMIT prevents a planner flattening the typed point seam into a library scan.
INSERT INTO catalog_index_entries
SELECT s.*,$2::bigint
FROM unnest($3::text[],$4::uuid[]) q(kind,media_id)
JOIN LATERAL (
    SELECT s.* FROM catalog_index_source s
    WHERE s.kind=q.kind AND s.media_id=q.media_id AND s.library_id=$1
    LIMIT 1
) s ON true;

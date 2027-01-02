-- At most a page of IDs plus the local worker. Never trust a client ID
-- (or a previous scope check) to grant access to a file or a file name.
SELECT j.file_id AS "file_id!", j.kind AS "kind!", j.job_state AS "state!",
       j.attempts AS "attempts!", j.failure AS "failure?",
       greatest(0,ceil(extract(epoch FROM j.available_at-now())))::bigint AS "delay!",
       CASE WHEN j.token=$4 AND j.job_state='leased' THEN f.filename END AS "working?"
FROM playback_marker_queue j
JOIN users u ON u.id=$1 AND u.is_active
-- Limit source lookups to one per selected job. Inlining this view
-- can otherwise walk the entire library on a custom plan.
CROSS JOIN LATERAL (
    SELECT filename FROM playback_marker_sources
    WHERE file_id=j.file_id AND library_id=j.library_id
    LIMIT 1
) f
WHERE j.library_id=$2 AND j.file_id=ANY($3::uuid[])
  AND (SELECT ferrex.content_account_can_read_library($1,$2))

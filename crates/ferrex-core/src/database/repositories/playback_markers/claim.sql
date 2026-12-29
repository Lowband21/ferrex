-- A crash expires the lease. Rotation or deletion makes an old completion a
-- no-op. Never hold a pool connection over the duration of a file read.
-- Check policy once per library and read its first eligible job from
-- the partial index. A pause must stay cheap even during a full rescan.
WITH enabled AS MATERIALIZED (
    SELECT l.id FROM libraries l
    LEFT JOIN playback_marker_settings p ON p.library_id=l.id
    WHERE l.enabled AND l.library_type IN ('movies','tvshows')
      AND ferrex.marker_work_allowed(p.policy)
-- Bound source validation too. A newly imported file can be visible
-- before its catalog reference or belong to more than one episode.
), ready AS MATERIALIZED (
    SELECT candidate.* FROM enabled l
    CROSS JOIN LATERAL (
        SELECT j.file_id,j.library_id,j.priority,j.available_at
        FROM playback_marker_jobs j
        WHERE j.library_id=l.id AND j.available_at<=now() AND j.attempts<4
        ORDER BY j.priority DESC,j.available_at,j.file_id
        LIMIT 8 FOR UPDATE OF j SKIP LOCKED
    ) candidate
    ORDER BY candidate.priority DESC,candidate.available_at,candidate.file_id LIMIT 8
), checked AS MATERIALIZED (
    SELECT r.file_id AS requested, r.priority,r.available_at,s.file_id
    FROM ready r LEFT JOIN LATERAL (
        SELECT file_id FROM playback_marker_sources
        WHERE file_id=r.file_id AND library_id=r.library_id LIMIT 1
    ) s ON true
), deferred AS (
    -- No media read or decoder attempt. Retire any expired token even if
    -- the source is later repaired before the next poll.
    UPDATE playback_marker_jobs j
        SET token=gen_random_uuid(), failure='indexing',
            available_at=now()+CASE
                WHEN j.failure IS DISTINCT FROM 'indexing' THEN interval '1 minute'
                WHEN now()-j.requested_at < interval '1 hour' THEN interval '5 minutes'
                ELSE interval '6 hours' END
    FROM checked r WHERE r.file_id IS NULL AND j.file_id=r.requested
), chosen AS (
    SELECT file_id FROM checked WHERE file_id IS NOT NULL
    ORDER BY priority DESC,available_at,file_id LIMIT 1
), leased AS (
    UPDATE playback_marker_jobs j SET available_at=now()+interval '2 minutes',
        token=gen_random_uuid(),attempts=attempts+1, failure=NULL
    FROM chosen c WHERE j.file_id=c.file_id
    RETURNING j.file_id,j.token,j.kind,j.opening_retry_stamp
)
SELECT j.file_id AS "file!", j.token AS "token!", j.kind AS "kind!",
       j.opening_retry_stamp AS "opening_retry_stamp?",
       s.library_id AS "library!", s.media_id AS "media!", s.series_id AS "series?",
       s.season AS "season?", s.episode AS "episode?", s.file_path AS "path!",
       s.paths AS "roots!", s.duration AS "duration?", s.file_size AS "size!",
       p.policy AS "policy?", i.source_modified_ms AS "inspected_at?",
       ferrex.catalog_index_number(i.facts->>'duration') AS "inspected_duration?"
FROM leased j
JOIN playback_marker_sources s USING(file_id)
LEFT JOIN playback_marker_settings p ON p.library_id=s.library_id
LEFT JOIN media_inspections i ON i.media_file_id=s.file_id AND i.source_size=s.file_size

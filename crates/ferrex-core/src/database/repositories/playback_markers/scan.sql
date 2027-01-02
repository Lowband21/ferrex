-- A file request takes priority over bulk work. Count the actual upserts,
-- never the number on a previously loaded or filtered page.
WITH scheduled AS (
    INSERT INTO playback_marker_jobs(file_id,library_id,kind,priority)
    SELECT file_id,library_id,$3,CASE WHEN $2::uuid IS NULL THEN 1 ELSE 3 END
    FROM playback_marker_sources WHERE library_id=$1 AND ($2 IS NULL OR file_id=$2)
    ORDER BY file_id
    ON CONFLICT(file_id) DO UPDATE SET token=gen_random_uuid(),
        kind=excluded.kind,priority=excluded.priority,requested_at=now(),
        attempts=0,available_at=now(),failure=NULL,opening_retry_stamp=NULL
    WHERE playback_marker_jobs.library_id=excluded.library_id
    RETURNING priority
)
INSERT INTO playback_marker_scans(library_id,priority,kind,total)
SELECT $1,priority,$3,count(*) FROM scheduled GROUP BY priority
ON CONFLICT(library_id,priority) DO UPDATE
SET requested_at=excluded.requested_at,kind=excluded.kind,total=excluded.total,
    completed=0,carried_over=false

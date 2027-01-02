-- Never expand a stale file selection to an entire series or library.
-- A moved, unavailable, reassigned or ambiguous anchor admits no work.
WITH members AS MATERIALIZED (
    SELECT f.file_id
    FROM playback_marker_sources anchor
    JOIN playback_marker_sources f USING(library_id,series_id,season)
    WHERE anchor.library_id=$1 AND anchor.file_id=$2
      AND anchor.series_id=$3 AND anchor.season=$4 AND anchor.season>0
), cancelled AS (
    DELETE FROM playback_marker_jobs j USING members c
    WHERE $5::text='cancel' AND j.library_id=$1 AND j.file_id=c.file_id
), scheduled AS (
    INSERT INTO playback_marker_jobs(file_id,library_id,kind,priority)
    SELECT file_id,$1,$5,2 FROM members WHERE $5<>'cancel' ORDER BY file_id
    ON CONFLICT(file_id) DO UPDATE SET token=gen_random_uuid(),
        kind=excluded.kind,priority=excluded.priority,requested_at=now(),
        attempts=0,available_at=now(),failure=NULL,opening_retry_stamp=NULL
    WHERE playback_marker_jobs.library_id=excluded.library_id
    RETURNING file_id
), receipt AS (
    INSERT INTO playback_marker_scans AS b(library_id,priority,kind,total)
    SELECT $1,2,$5,count(*) FROM scheduled HAVING count(*)>0
    ON CONFLICT(library_id,priority) DO UPDATE
    SET requested_at=excluded.requested_at,kind=excluded.kind,total=excluded.total,
        completed=0,carried_over=false
)
SELECT EXISTS(SELECT FROM members) AS "current!"

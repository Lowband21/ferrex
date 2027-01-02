-- Keep one small receipt per explicit scope, including when the last job
-- has left the queue. Priority 1 = library, 2 = season, 3 = file. An
-- enqueue is one transaction, so every member shares its requested_at.
-- The token of an individual job still fences all publications.
SET LOCAL search_path = ferrex, public;

CREATE TABLE ferrex.playback_marker_scans (
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    priority smallint NOT NULL CHECK (priority BETWEEN 1 AND 3),
    requested_at timestamptz NOT NULL DEFAULT now(),
    kind text NOT NULL CHECK (kind IN ('chapters','analyze')),
    total bigint NOT NULL CHECK (total > 0),
    completed bigint NOT NULL DEFAULT 0 CHECK (completed >= 0 AND completed <= total),
    carried_over boolean NOT NULL DEFAULT false,
    PRIMARY KEY(library_id,priority)
);

-- The earlier worker deleted completed jobs. Only claim a denominator for
-- the part still here, and mark that explicitly. Never enqueue on upgrade.
INSERT INTO ferrex.playback_marker_scans
    (library_id,priority,requested_at,kind,total,carried_over)
SELECT DISTINCT ON (library_id,priority)
       library_id,priority,requested_at,kind,count(*),true
FROM playback_marker_jobs
WHERE priority BETWEEN 1 AND 3 AND kind IN ('chapters','analyze')
GROUP BY library_id,priority,requested_at,kind
ORDER BY library_id,priority,requested_at DESC,kind;

-- A live fourth attempt isn't a failure. An expired fourth lease is.
-- Old leases, including those remaining after a crash, are never called
-- running without corroboration from the worker.
CREATE VIEW ferrex.playback_marker_queue AS
SELECT j.*,
    CASE
        WHEN attempts>=4 AND (failure IS NOT NULL OR available_at<=now()) THEN 'failed'
        WHEN failure='indexing' THEN 'indexing'
        WHEN available_at>now() AND attempts>0 AND failure IS NULL THEN 'leased'
        WHEN available_at>now() AND attempts>0 AND failure<>'yielded' THEN 'retrying'
        ELSE 'waiting'
    END AS job_state
FROM ferrex.playback_marker_jobs j;

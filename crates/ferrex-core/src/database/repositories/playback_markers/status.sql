-- Poll only jobs and the three most recent requests. No catalog walk,
-- per-season pricing, decoder work or visibility into other libraries.
WITH allowed AS MATERIALIZED (
    SELECT l.id, p.policy, ferrex.marker_work_allowed(p.policy - 'paused') AS in_window,
           extract(epoch FROM date_trunc('day', now() AT TIME ZONE 'UTC')
               + make_interval(hours => (p.policy->>'from_hour')::int)
               - (now() AT TIME ZONE 'UTC')) AS until_start
    FROM libraries l
    JOIN users u ON u.id=$1 AND u.is_active
    LEFT JOIN playback_marker_settings p ON p.library_id=l.id
    WHERE l.id=$2 AND l.enabled AND l.library_type IN ('movies','tvshows')
      AND ferrex.content_account_can_read_library(u.id,l.id)
), states AS (
    -- Classify a job once, before assembling the counters. A priority has
    -- at most five states, regardless of the size of the scan.
    SELECT j.priority,j.job_state,count(*) AS n,count(b.library_id) AS in_run,
        min(j.failure) AS issue,min(j.available_at) AS ready,min(j.requested_at) AS oldest
    FROM allowed a
    JOIN playback_marker_queue j ON j.library_id=a.id
    LEFT JOIN playback_marker_scans b USING(library_id,priority,requested_at,kind)
    GROUP BY j.priority,j.job_state
), counts AS (
    SELECT priority,
        max(n) FILTER (WHERE job_state='waiting') AS waiting,
        max(n) FILTER (WHERE job_state='leased') AS leased,
        max(n) FILTER (WHERE job_state='indexing') AS indexing,
        max(n) FILTER (WHERE job_state='retrying') AS retrying,
        max(n) FILTER (WHERE job_state='failed') AS failed,
        max(issue) FILTER (WHERE job_state='failed') AS terminal_issue,
        max(issue) FILTER (WHERE job_state='retrying') AS transient_issue,
        min(ready) FILTER (WHERE job_state='retrying') AS retry_at,
        min(oldest) FILTER (WHERE job_state<>'failed') AS oldest,
        (sum(in_run) FILTER (WHERE job_state<>'failed'))::bigint AS run_pending,
        max(in_run) FILTER (WHERE job_state='failed') AS run_failed
    FROM states
    GROUP BY priority
)
SELECT a.policy AS "policy?",
       CASE WHEN NOT a.in_window THEN
           ceil(a.until_start+CASE WHEN a.until_start<0 THEN 86400 ELSE 0 END)::bigint
       END AS "opens_in?",
       scope.priority AS "priority!",
       coalesce(c.waiting,0) AS "waiting!", coalesce(c.leased,0) AS "leased!",
       coalesce(c.indexing,0) AS "indexing!", coalesce(c.retrying,0) AS "retrying!",
       coalesce(c.failed,0) AS "failed!", c.terminal_issue AS "terminal_issue?",
       c.transient_issue AS "transient_issue?",
       ceil(extract(epoch FROM c.retry_at-now()))::bigint AS "retry_in?",
       floor(extract(epoch FROM now()-c.oldest))::bigint AS "age?",
       (extract(epoch FROM b.requested_at) * 1000000)::bigint AS "requested_at_us?",
       b.kind AS "kind?", b.total AS "total?", b.completed AS "completed?",
       floor(extract(epoch FROM now()-b.requested_at))::bigint AS "run_age?",
       b.carried_over AS "carried_over?",
       coalesce(c.run_pending,0) AS "run_pending!", coalesce(c.run_failed,0) AS "run_failed!"
FROM allowed a
CROSS JOIN (VALUES (0::smallint),(1),(2),(3)) scope(priority)
LEFT JOIN counts c ON c.priority=scope.priority
LEFT JOIN playback_marker_scans b ON b.library_id=a.id AND b.priority=scope.priority
ORDER BY b.requested_at DESC NULLS LAST,scope.priority

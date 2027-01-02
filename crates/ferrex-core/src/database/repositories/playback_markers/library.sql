SELECT settings.policy AS "policy?", totals.*,
       coalesce((SELECT bytes FROM playback_marker_storage WHERE library_id=l.id),0) AS "cache_bytes!"
FROM libraries l
JOIN users u ON u.id=$1 AND u.is_active
LEFT JOIN playback_marker_settings settings ON settings.library_id=l.id
CROSS JOIN LATERAL (
  -- Reuse the total scan to price all displayed seasons. A filtered or
  -- paginated file list must not understate the cost of a season request.
  SELECT GROUPING(f.series_id)=1 AS "whole!",
      f.series_id AS "series?", f.season AS "season?",
      count(*) AS "total!",
      count(m.file_id) AS "checked!",
      count(*) FILTER (WHERE m.analyzed) AS "analyzed!",
      count(*) FILTER (WHERE jsonb_array_length(m.chapters)>0) AS "with_chapters!",
      count(*) FILTER (WHERE jsonb_array_length(m.recognized)>0 OR (m.sidecar IS NOT NULL AND NOT m.sidecar_pending)) AS "recognized!",
      count(*) FILTER (WHERE jsonb_array_length(m.suggestions)>0) AS "with_suggestions!",
      count(*) FILTER (WHERE m.reports <> '[]') AS "reported!",
      count(*) FILTER (WHERE j.job_state<>'failed') AS "queued!",
      count(*) FILTER (WHERE j.job_state='failed') AS "failed!",
      -- Estimate compressed bytes by the bounded windows on this file's
      -- average bitrate. Recurring endings share the tail read. VBR, seek
      -- preroll, cached features and header probes affect actual storage I/O.
      coalesce(sum(ceil(greatest(f.file_size,0)::numeric *
          (least(1.0/3, 900.0/nullif(greatest(f.duration,0),0))
           + CASE WHEN f.is_movie THEN 0
                  ELSE least(1.0/3,240.0/nullif(greatest(f.duration,0),0)) END)
         )),0)::bigint AS "estimated_read_bytes!"
  FROM playback_marker_sources f
  LEFT JOIN playback_markers m ON m.file_id=f.file_id AND m.media_id=f.media_id AND NOT m.stale
  LEFT JOIN playback_marker_queue j ON j.file_id=f.file_id
  WHERE f.library_id=l.id
  GROUP BY GROUPING SETS ((), (f.series_id,f.season))
  HAVING GROUPING(f.series_id)=1 OR (f.series_id,f.season) IN (
      SELECT * FROM unnest($3::uuid[],$4::smallint[])
  )
) AS totals
WHERE l.id=$2 AND l.enabled AND l.library_type IN ('movies','tvshows')
  AND ferrex.content_account_can_read_library(u.id,l.id)

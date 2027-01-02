SELECT f.file_id AS "file_id!", f.series_id AS "series?", f.season AS "season?",
       concat_ws(' · ',coalesce(mv.title,tv.title),f.filename) AS "name!", m.revision AS "revision?",
       m.duration_ms AS "duration_ms?",
       coalesce(jsonb_array_length(m.chapters),0) AS "chapters!",
       coalesce(jsonb_array_length(m.recognized),0) AS "recognized!",
       coalesce(jsonb_array_length(m.suggestions),0) AS "suggestions!",
       m.edited IS NOT NULL AS "edited!",
       coalesce(m.analyzed,false) AS "analyzed!",
       coalesce(m.reports<>'[]',false) AS "reported!",
       coalesce(j.job_state<>'failed',false) AS "queued!",
       coalesce(j.job_state='failed',false) AS "failed!"
FROM playback_marker_sources f
LEFT JOIN movie_references mv ON f.is_movie AND mv.id=f.media_id AND mv.library_id=f.library_id
LEFT JOIN series tv ON tv.id=f.series_id AND tv.library_id=f.library_id
LEFT JOIN playback_markers m ON m.file_id=f.file_id AND m.media_id=f.media_id AND NOT m.stale
LEFT JOIN playback_marker_queue j ON j.file_id=f.file_id
WHERE f.library_id=$2 AND (SELECT ferrex.content_account_can_read_library($1,$2))
  AND (NOT $5::boolean OR j.job_state='failed')
  AND ($3::text IS NULL OR strpos(lower(f.filename),lower($3))>0
       OR strpos(lower(coalesce(mv.title,tv.title)),lower($3))>0)
  -- Reports first. Resolve the cursor's group only within this library.
  AND ($4::uuid IS NULL OR (coalesce(m.reports='[]',true),f.file_id) >
       (NOT EXISTS (
            SELECT FROM playback_markers p
            JOIN playback_marker_sources s USING (file_id,media_id)
            WHERE p.file_id=$4 AND s.library_id=$2 AND NOT p.stale AND p.reports<>'[]'
        ),$4))
ORDER BY "reported!" DESC,f.file_id
LIMIT 51

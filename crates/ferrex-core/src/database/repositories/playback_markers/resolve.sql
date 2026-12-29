SELECT m.file_path AS "file_path!", m.media_id AS "media_id!",
       m.source_stamp AS "source_stamp!", m.is_movie AS "is_movie!",
       m.revision AS "revision!", m.duration_ms AS "duration_ms!",
       m.source_revision AS "source_revision!",
       m.published AS "published!", m.policy AS "policy?",
       -- A suppressed or withdrawn roll cannot orphan an active delivery
       -- or a real bookmark on this clock. Unbound titles and live cue
       -- reads never need the slower last-position lookup.
       ($7::uuid IS NULL AND EXISTS (
           SELECT FROM watch_viewings v
           WHERE v.owner_id=$1 AND v.ending_file_id=$5
             AND v.ending_revision=m.source_revision
             AND (v.last_confirmed_at IS NOT NULL OR NOT v.playback_closed)
       )) AS "prior_clock!",
       m.warning AS "warning!", CASE WHEN NOT m.template_held THEN m.approved END AS "approved?",
       t.id AS "example?", t.start_ms AS "example_start?",t.end_ms AS "example_end?"
FROM playback_marker_active m
LEFT JOIN playback_marker_themes t ON t.original=m.file_id AND t.library_id=m.library_id
  AND t.series_id=m.series_id AND t.season=m.season
JOIN account_content_policies p ON p.account_id=$1 AND p.revision=$2
JOIN users u ON u.id=p.account_id AND u.is_active
JOIN content_access_server a ON a.server_id=$3 AND a.corpus_revision=$4
WHERE m.file_id=$5 AND m.library_id=ANY($6::uuid[])
  AND ferrex.content_account_can_read_library($1,m.library_id)
  AND ($7::uuid IS NULL OR EXISTS (
      SELECT FROM playbacks d WHERE d.id=$7 AND d.user_id=$1
      AND d.media_file_id=m.file_id AND d.marker_source_revision=m.source_revision
      AND d.stream IS NULL
      AND d.device_session_id IS NOT DISTINCT FROM $8
      AND d.used_at>now()-interval '1 day'))

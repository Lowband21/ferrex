INSERT INTO playback_markers AS m
    (file_id,media_id,source_stamp,duration_ms,chapters,recognized,sidecar,suggestions,
     published,analyzed,sidecar_pending)
VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
ON CONFLICT (file_id) DO UPDATE SET
    media_id=excluded.media_id,source_stamp=excluded.source_stamp,
    duration_ms=excluded.duration_ms,chapters=excluded.chapters,
    recognized=excluded.recognized,sidecar=excluded.sidecar,
    sidecar_pending=excluded.sidecar_pending,
    suggestions=excluded.suggestions,published=excluded.published,
    stale=false,updated_at=now(),analyzed=excluded.analyzed,
    edit_stamp=CASE WHEN m.media_id=excluded.media_id AND m.duration_ms=excluded.duration_ms
      AND m.source_stamp=excluded.source_stamp THEN m.edit_stamp END,
    previous_edit=CASE WHEN m.media_id=excluded.media_id AND m.duration_ms=excluded.duration_ms
      AND m.source_stamp=excluded.source_stamp THEN m.previous_edit END,
    revision=CASE WHEN (m.media_id,m.source_stamp,m.duration_ms,m.recognized,
                        m.sidecar,m.sidecar_pending,m.suggestions,m.published)
        IS NOT DISTINCT FROM (excluded.media_id,excluded.source_stamp,excluded.duration_ms,
            excluded.recognized,excluded.sidecar,excluded.sidecar_pending,
            excluded.suggestions,excluded.published)
        THEN m.revision ELSE gen_random_uuid() END

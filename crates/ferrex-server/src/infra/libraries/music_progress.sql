-- Saved results for this scan, independent of playback activity. No
-- track-level evidence aggregation on every management console refresh.
WITH visible AS (
    SELECT l.id, l.music_lookup, s.generation, s.completed_at,
           coalesce(s.completed_at IS NOT NULL AND s.music_generation=s.generation,false) AS ready
      FROM ferrex.libraries l
      LEFT JOIN ferrex.catalog_scans s ON s.library_id=l.id
     WHERE l.id=ANY($1::uuid[]) AND l.enabled AND l.library_type='music'
       AND l.private_owner_id IS NULL AND ferrex.content_account_can_read_library($2,l.id)
),
albums AS (
    SELECT v.id, v.ready, v.completed_at, v.music_lookup, i.id AS album, a.item_id AS artwork,
           m.chosen, m.skipped, m.retry_at, m.album_id AS assessed,
           CASE WHEN m.retry_at IS NOT NULL THEN m.comparison->'diagnostic' END AS diagnostic
      FROM visible v
      LEFT JOIN ferrex.catalog_items i ON i.library_id=v.id AND i.kind='music.release'
      LEFT JOIN ferrex.catalog_artwork a ON a.library_id=v.id AND a.item_id=i.id AND a.slot='cover'
      LEFT JOIN ferrex.catalog_music_matches m ON m.library_id=v.id AND m.album_id=i.id
        AND m.generation=v.generation AND m.album_revision=i.revision
        AND v.ready AND v.music_lookup
)
SELECT id AS "library!", ready AS "ready!", music_lookup AS "enabled!", completed_at AS "completed?",
       count(album) AS "total!", count(artwork) AS "illustrated!",
       count(chosen) AS "matched!",
       count(*) FILTER (WHERE skipped) AS "kept!",
       count(*) FILTER (WHERE assessed IS NOT NULL AND NOT skipped AND chosen IS NULL AND retry_at IS NULL) AS "review!",
       count(retry_at) AS "waiting!",
       min(retry_at) AS "retry?",
       (array_agg(diagnostic ORDER BY retry_at,album)
            FILTER (WHERE retry_at IS NOT NULL))[1] AS "diagnostic?"
  FROM albums
 GROUP BY id, ready, music_lookup, completed_at
 ORDER BY id

-- The page has been filtered for the requesting account. Only enrich
-- available Music items in this page. The key is the occurrence index.
SELECT q.occurrence AS "occurrence!", i.revision AS "revision!",
       a.revision AS "cover?",
       left(coalesce(n.notes#>>'{music,artists,0}',n.notes#>>'{music,album_artists,0}'),256) AS "artist?",
       left(n.notes#>>'{music,album}',256) AS "album?",
       n.notes#>>'{music,duration_ms}' AS "tag_ms?",
       audio.duration_ms AS "duration_ms?"
  FROM unnest($1::uuid[],$2::uuid[],$3::uuid[]) q(lib,item,occurrence)
  JOIN ferrex.catalog_items i ON i.library_id=q.lib AND i.id=q.item AND i.family='music'
  JOIN ferrex.libraries l ON l.id=q.lib AND l.enabled AND l.library_type='music'
      AND l.private_owner_id IS NULL
  LEFT JOIN ferrex.catalog_artwork a ON a.library_id=q.lib AND a.item_id=q.item AND a.slot='cover'
  LEFT JOIN ferrex.catalog_display_notes n ON n.library_id=q.lib AND n.item_id=q.item
  LEFT JOIN ferrex.catalog_music_audio audio ON audio.library_id=q.lib AND audio.id=q.item
      AND i.kind='music.recording' AND n.notes#>>'{music,duration_ms}' IS NULL

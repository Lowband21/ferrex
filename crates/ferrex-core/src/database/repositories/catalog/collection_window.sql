-- In named order, with repetitions, after collection membership and the
-- current viewer's permissions have been established.
SELECT q.ord AS "ord!", e.title AS "title!", e.kind AS "kind!",
       e.revision AS "revision!", a.revision AS "cover?",
       l.library_type AS "family!", coalesce(
           n.notes#>>'{music,album_artists,0}',n.notes#>>'{music,artists,0}'
       ) AS "artist?"
  FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY q(lib,id,ord)
  JOIN ferrex.libraries l ON l.id=q.lib AND l.enabled AND l.private_owner_id IS NULL
       AND l.library_type IN ('music','mixed_video')
  JOIN LATERAL (SELECT * FROM ferrex.catalog_entries i
                 WHERE i.library_id=q.lib AND i.id=q.id AND i.available LIMIT 1) e ON true
  LEFT JOIN ferrex.catalog_artwork a ON a.library_id=q.lib AND a.item_id=q.id AND a.slot='cover'
  LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=q.lib AND n.item_id=q.id
 ORDER BY q.ord

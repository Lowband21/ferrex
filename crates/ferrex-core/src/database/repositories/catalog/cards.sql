-- One bounded projection for an already authorized page of occurrences.
-- Keep the ordinal and edition, even if the same child is present twice.
WITH requested AS (
    SELECT p.ord,p.lib,p.id,p.edition,i.kind,n.notes,p.show_still
      FROM unnest($1::uuid[],$2::uuid[],$3::uuid[],$5::boolean[]) WITH ORDINALITY p(lib,id,edition,show_still,ord)
      JOIN ferrex.catalog_items i ON i.library_id=p.lib AND i.id=p.id
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=p.lib AND n.item_id=p.id
), works AS (
    SELECT DISTINCT lib, notes#>>'{anime,episode_key}' AS work
      FROM requested WHERE kind='tv.episode' AND notes#>>'{anime,episode_key}' IS NOT NULL
), versions AS (
    SELECT w.lib,w.work,sum(v.plays)::bigint AS plays,bool_or(v.finished OR v.plays>0) AS finished
      FROM works w JOIN ferrex.catalog_media_notes n
        ON n.library_id=w.lib AND n.notes#>>'{anime,episode_key}'=w.work
      JOIN ferrex.catalog_items i ON i.library_id=w.lib AND i.id=n.item_id AND i.kind='tv.episode'
      JOIN ferrex.catalog_viewers v ON v.account_id=$4 AND v.library_id=w.lib AND v.item_id=n.item_id
     GROUP BY w.lib,w.work
)
SELECT r.ord AS "ord!",r.kind AS "kind!",
       r.notes#>>'{music,album_artists,0}' AS "lead?",
       r.notes#>>'{music,artists,0}' AS "artist?",
       r.notes#>>'{music,artists,1}' AS "second?",
       r.notes#>>'{music,album}' AS "album?",
       coalesce(r.notes#>>'{music,codec}',r.notes#>>'{anime,format}') AS "quality?",
       ARRAY(SELECT value FROM jsonb_array_elements_text(
          CASE WHEN jsonb_typeof(r.notes#>'{music,genres}')='array' THEN r.notes#>'{music,genres}'
               WHEN jsonb_typeof(r.notes#>'{anime,genres}')='array' THEN r.notes#>'{anime,genres}'
               ELSE '[]'::jsonb END) LIMIT 6) AS "genres!",
       r.notes#>>'{music,track}' AS "track?",
       r.notes#>>'{music,disc}' AS "disc?",
       r.notes#>>'{music,video}' AS "video?",
       r.notes#>>'{music,duration_ms}' AS "tag_ms?",
       r.notes#>>'{anime,series}' AS "series?",
       r.notes#>>'{anime,season}' AS "season?",
       r.notes#>>'{anime,episode}' AS "number?",
       r.notes#>>'{anime,absolute}' AS "absolute?",
       coalesce(r.notes#>>'{music,year}',r.notes#>>'{anime,year}') AS "year?",
       shot.revision AS "still?",shot.width AS "sw?",shot.height AS "sh?",
       timing.ms AS "duration_ms?",v.position_ms AS "position_ms?",
       coalesce(shared.is_watched,versions.finished,
                v.finished OR (r.kind IN ('film.movie','tv.episode') AND v.plays>0),false) AS "finished!",
       coalesce(shared.completion_count,versions.plays,v.plays,0)::bigint AS "plays!",
       coalesce(v.favorite,false) AS "favorite!",coalesce(v.rating,0)::smallint AS "rating!"
  FROM requested r
  LEFT JOIN ferrex.catalog_artwork shot ON r.show_still AND shot.slot='thumbnail'
       AND (r.kind='tv.episode' OR
            (r.kind='music.recording' AND r.notes#>>'{music,video}'='true'))
       AND shot.library_id=r.lib AND shot.item_id=r.id
  LEFT JOIN ferrex.catalog_viewers v ON v.account_id=$4 AND v.library_id=r.lib AND v.item_id=r.id
  LEFT JOIN ferrex.shared_catalog_completions shared
        ON shared.account_id=$4 AND shared.library_id=r.lib AND shared.item_id=r.id
  LEFT JOIN versions ON r.kind='tv.episode' AND versions.lib=r.lib AND versions.work=r.notes#>>'{anime,episode_key}'
  LEFT JOIN LATERAL (
      SELECT CASE WHEN count(coalesce(p.end_ms-p.start_ms,p.duration_ms))=count(*)
                   THEN sum(coalesce(p.end_ms-p.start_ms,p.duration_ms))::bigint END AS ms
        FROM ferrex.catalog_manifest_parts p
       WHERE r.kind IN ('film.movie','tv.episode','music.recording')
         AND (r.kind<>'music.recording' OR r.notes#>>'{music,duration_ms}' IS NULL)
         AND p.library_id=r.lib AND p.item_id=r.id
         AND (r.edition IS NULL OR p.edition_id=r.edition)
       GROUP BY p.edition_id,p.rendition_id,p.preference
       ORDER BY bool_and(p.available) DESC,p.preference,p.edition_id,p.rendition_id LIMIT 1
  ) timing ON true
 ORDER BY r.ord

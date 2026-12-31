-- Resolve progress from this listener and this edition only. No activity
-- means no suggestion. Prefer the last track's own bookmark, then the next
-- available unfinished track in album order (including a later disc).
WITH songs AS MATERIALIZED (
    SELECT p.position AS ordinal,p.child_id AS item,
           coalesce(n.notes#>>'{music,disc}','1') AS disc,
           CASE WHEN n.notes#>>'{music,duration_ms}' ~ '^[0-9]{1,12}$'
                THEN (n.notes#>>'{music,duration_ms}')::bigint END AS ms,
           v.last_play,coalesce(v.finished,false) AS finished,
           CASE WHEN NOT v.finished AND v.position_ms>0 THEN v.position_ms END AS bookmark
      FROM ferrex.catalog_placements p
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=p.library_id AND n.item_id=p.child_id
      LEFT JOIN ferrex.catalog_viewers v ON v.library_id=p.library_id AND v.item_id=p.child_id AND v.account_id=$3
     WHERE p.library_id=$1 AND p.parent_id=$2 AND p.scheme='album'
), recent AS (
    SELECT ordinal FROM songs
     WHERE last_play IS NOT NULL AND (finished OR bookmark IS NOT NULL)
     ORDER BY last_play DESC,ordinal DESC LIMIT 1
), focus AS (
    SELECT s.ordinal,s.item,e.title,s.bookmark
      FROM recent r CROSS JOIN songs s
      CROSS JOIN LATERAL (
          SELECT title FROM ferrex.catalog_entries
           WHERE library_id=$1 AND id=s.item AND kind='music.recording' AND available
           LIMIT 1
      ) e
     WHERE NOT s.finished AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges i
             WHERE i.library_id=$1 AND i.item_id=s.item)
     ORDER BY CASE WHEN s.ordinal=r.ordinal AND s.bookmark IS NOT NULL THEN 0
                   WHEN s.ordinal>r.ordinal THEN 1 ELSE 2 END,s.ordinal
     LIMIT 1
), totals AS (
    SELECT count(*) AS tracks,count(DISTINCT disc) AS discs,
           CASE WHEN count(ms)=count(*) THEN sum(ms)::bigint END AS length
      FROM songs
)
SELECT t.tracks AS "tracks!",t.discs AS "discs!",t.length AS "length?",
       f.item AS "item?",f.ordinal AS "ordinal?",f.title AS "title?",f.bookmark AS "bookmark?"
  FROM totals t LEFT JOIN focus f ON true

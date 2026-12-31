-- Series can reference the same episode in several orders, with or without
-- a season. A film in Story is still a separate decision, as is a franchise.
WITH root AS (
    SELECT id,kind FROM ferrex.catalog_items
     WHERE library_id=$2 AND id=$3 AND family='mixed_video'
), selected AS (
    SELECT id FROM root WHERE kind IN ('film.movie','tv.episode')
    UNION
    SELECT p.child_id FROM root r
      JOIN ferrex.catalog_placements p ON p.library_id=$2 AND p.parent_id=r.id
      JOIN ferrex.catalog_items i ON i.library_id=$2 AND i.id=p.child_id
     WHERE i.kind='tv.episode' AND (r.kind='tv.series' OR (r.kind='tv.season' AND p.scheme='episode'))
    UNION
    SELECT p.child_id FROM root r
      JOIN ferrex.catalog_placements s ON s.library_id=$2 AND s.parent_id=r.id AND s.scheme='season'
      JOIN ferrex.catalog_placements p ON p.library_id=$2 AND p.parent_id=s.child_id AND p.scheme='episode'
     WHERE r.kind='tv.series'
), playable AS (
    SELECT s.id,coalesce(l.target_key,
           CASE WHEN e.kind='tv.episode' THEN 'episode:' || (n.notes#>>'{anime,episode_key}') END,
           ferrex.catalog_video_watch_key($2,s.id)) AS identity
      FROM selected s
      JOIN ferrex.catalog_entries e ON e.library_id=$2 AND e.id=s.id AND e.available
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=$2 AND n.item_id=s.id
      LEFT JOIN ferrex.reviewed_watch_versions l ON l.library_id=$2 AND l.item_id=s.id
     WHERE e.kind IN ('film.movie','tv.episode')
), targets AS (
    SELECT DISTINCT ON (identity) id,identity FROM playable ORDER BY identity,id
)
SELECT t.id AS "id!",t.identity AS "identity!",
       coalesce(g.is_watched,EXISTS (
          SELECT FROM ferrex.catalog_watch_peers p JOIN ferrex.catalog_viewers v
            ON v.account_id=$1 AND v.library_id=p.library_id AND v.item_id=p.peer_id
           WHERE p.library_id=$2 AND p.item_id=t.id AND (v.finished OR v.plays>0)
       )) AS "watched!"
  FROM targets t LEFT JOIN ferrex.shared_catalog_completions g
    ON g.account_id=$1 AND g.library_id=$2 AND g.item_id=t.id
 ORDER BY t.identity

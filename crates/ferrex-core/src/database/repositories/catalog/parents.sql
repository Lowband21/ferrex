-- The exact placement also anchors a short row around the current title.
-- A different cut, duplicate occurrence or second album must not silently
-- turn into a link to a different running order.
WITH linked AS MATERIALIZED (
    SELECT p.parent_id,
           CASE WHEN count(*) FILTER (WHERE p.scheme IN ('episode','album'))=1
                THEN min(p.position) FILTER (WHERE p.scheme='album' OR
                     (p.scheme='episode' AND NOT ferrex.catalog_superseded(p.library_id,p.id,p.child_id)))
           END AS ordinal
      FROM ferrex.catalog_placements p
     WHERE p.library_id=$1 AND p.child_id=$2 AND p.parent_id<>$2
     GROUP BY p.parent_id
)
SELECT e.id AS "id!", e.kind AS "kind!", e.title AS "title!",
       e.revision AS "revision!", a.revision AS "cover?",
       d.revision AS "snapshot!",
       CASE WHEN p.ordinal IS NOT NULL AND EXISTS(
                    SELECT FROM ferrex.catalog_placements peer
                     WHERE peer.library_id=$1 AND peer.parent_id=p.parent_id
                       AND peer.scheme=CASE WHEN e.kind='tv.season' THEN 'episode' ELSE 'album' END
                       AND peer.child_id<>$2
            ) THEN p.ordinal END AS "ordinal?"
  FROM linked p
  JOIN ferrex.catalog_entries e ON e.library_id=$1 AND e.id=p.parent_id
  JOIN ferrex.catalog_directory d ON d.library_id=e.library_id AND d.enabled
  LEFT JOIN ferrex.catalog_artwork a
    ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
 WHERE e.available AND e.kind=ANY($3::text[])
 ORDER BY array_position($3::text[],e.kind),e.title,e.id LIMIT 16

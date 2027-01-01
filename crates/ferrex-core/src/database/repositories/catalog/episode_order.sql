-- Only a single, published occurrence in the viewer's active series order
-- can supply an automatic tail. A superseded file keeps its own playback.
WITH selected AS MATERIALIZED (
    SELECT pick.scheme
      FROM unnest($5::text[]) WITH ORDINALITY AS pick(scheme,priority)
      LEFT JOIN ferrex.catalog_viewers v ON v.library_id=$1 AND v.item_id=$2 AND v.account_id=$4
     WHERE EXISTS (SELECT 1 FROM ferrex.catalog_orderings o
                    WHERE o.library_id=$1 AND o.parent_id=$2 AND o.scheme=pick.scheme)
     ORDER BY (pick.scheme=v.watch_order) DESC NULLS LAST,pick.priority
     LIMIT 1
)
SELECT o.scheme AS "scheme!", min(o.position) AS "position!"
  FROM ferrex.catalog_play_order o JOIN selected s USING(scheme)
 WHERE o.library_id=$1 AND o.parent_id=$2 AND o.child_id=$3
 GROUP BY o.scheme
HAVING count(*)=1

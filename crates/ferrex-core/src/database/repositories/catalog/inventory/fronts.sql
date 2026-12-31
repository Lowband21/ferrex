-- The publication journal has one row per changed identity, including removals.
-- Seek by revision. Never walk the whole library to find the next missing cover.
WITH changes AS MATERIALIZED (
    SELECT c.item_id,c.revision,c.removed
      FROM ferrex.catalog_changes c
     WHERE c.library_id=$1 AND c.revision>$3 AND c.revision<=$4
     ORDER BY c.revision LIMIT 512
), albums AS MATERIALIZED (
    SELECT c.item_id,c.revision
      FROM changes c JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=c.item_id
     WHERE NOT c.removed AND i.kind='music.release'
       AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                        WHERE a.library_id=$1 AND a.item_id=c.item_id AND a.slot='cover')
), batch AS (
    SELECT a.revision,a.item_id,f.release_id,f.cached
      FROM albums a
      JOIN LATERAL (
          SELECT release_id,cached FROM ferrex.catalog_music_cover_candidates
           WHERE library_id=$1 AND generation=$2 AND album_id=a.item_id OFFSET 0
      ) f ON true
     ORDER BY a.revision LIMIT 8
)
SELECT boundary.through AS "through!", b.revision AS "revision?", b.item_id AS "album?",
       b.release_id AS "release?",b.cached AS "cached?"
  FROM (SELECT coalesce(max(revision),$4) AS through FROM changes) boundary
  LEFT JOIN batch b ON true
 ORDER BY b.revision

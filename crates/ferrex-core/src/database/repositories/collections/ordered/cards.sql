-- The caller supplies only the static Playlists already visible on this
-- directory page. Use the same row and position identities as the editor.
-- The repository resolves their targets for this reader before counting.
WITH requested AS (
    SELECT * FROM unnest($1::uuid[], $2::uuid[]) AS p(collection_id, legacy)
), candidates AS (
    SELECT e.collection_id, e.id, e.kind, e.target_id,
           coalesce(e.library_id,v.library_id) AS library, e.position_key AS position
      FROM requested p JOIN ferrex.ordered_collection_entries e USING (collection_id)
      LEFT JOIN ferrex.content_media_libraries v ON e.library_id IS NULL
          AND v.kind=e.kind AND v.id=e.target_id
     WHERE p.legacy IS NULL
    UNION ALL
    SELECT e.collection_id,e.id,'catalog'::text,e.item_id,e.library_id,e.position::numeric
      FROM requested p JOIN ferrex.playlist_collection_entries e USING (collection_id)
     WHERE e.library_id=p.legacy
)
SELECT collection_id AS "list!", id AS "entry!", kind AS "kind!",
       target_id AS "item!", library AS "library?"
  FROM candidates
 ORDER BY collection_id, position, id
 LIMIT $3

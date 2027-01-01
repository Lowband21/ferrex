-- Take a bounded sample from the same expansion as the actual client.
-- Include previously enabled but now empty shelves so they can be removed.
WITH sources AS (
    SELECT library_id AS id FROM ferrex.collection_occurrences
      WHERE collection_id=$1 AND kind='catalog'
    UNION SELECT unnest($3::uuid[])
), permitted AS (
    SELECT l.id,l.name FROM sources s
    JOIN ferrex.libraries l ON l.id=s.id AND l.enabled AND l.library_type='music'
      AND l.private_owner_id IS NULL AND l.id=ANY($2::uuid[])
    ORDER BY l.id
)
SELECT s.id AS "library!",s.name AS "name!",
       count(x.item) AS "tracks!",count(DISTINCT x.member) AS "included!",
       coalesce(jsonb_agg(x.item ORDER BY x.n) FILTER(WHERE x.item IS NOT NULL),'[]'::jsonb) AS "members!",
       coalesce(array_agg(left(e.title,256) ORDER BY x.n)
           FILTER(WHERE x.n>off.pos AND x.n<=off.pos+$6 AND e.title IS NOT NULL),'{}') AS "titles!"
  FROM permitted s
  CROSS JOIN LATERAL (SELECT CASE WHEN s.id=$4 THEN $5::bigint ELSE 0::bigint END AS pos) off
  LEFT JOIN LATERAL ferrex.collection_audio_members($1,s.id)
       WITH ORDINALITY x(member,item,position_key,track,duration_ms,n) ON true
  LEFT JOIN ferrex.catalog_entries e ON e.library_id=s.id AND e.id=x.item
       AND x.n>off.pos AND x.n<=off.pos+$6
 GROUP BY s.id,s.name
HAVING count(x.item)>0 OR s.id=ANY($3)
 ORDER BY s.id

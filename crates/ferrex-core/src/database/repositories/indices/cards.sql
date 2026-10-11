-- Warm presentation demand reads only the maintained scalar projection.
WITH requested AS (
    SELECT kind,media_id,position
    FROM unnest($1::text[],$2::uuid[]) WITH ORDINALITY AS r(kind,media_id,position)
)
SELECT r.position::bigint AS "position!",e.library_id AS "library_id?",
    e.title AS "title?",e.release_year AS "year?",
    left(e.overview,$4::integer) AS "synopsis?",
    e.poster_iid AS "poster_iid?",e.backdrop_iid AS "backdrop_iid?"
FROM requested r
LEFT JOIN catalog_index_entries e ON e.kind=r.kind AND e.media_id=r.media_id
    AND e.library_id=ANY($3::uuid[])
ORDER BY r.position

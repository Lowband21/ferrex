-- Warm presentation demand reads only the maintained scalar projection.
WITH requested AS (
    SELECT kind,media_id,position
    FROM unnest($1::text[],$2::uuid[]) WITH ORDINALITY AS r(kind,media_id,position)
)
SELECT r.position::bigint AS "position!",e.library_id AS "library_id?",
    e.title AS "title?",e.release_year AS "year?",
    left(e.overview,$4::integer) AS "synopsis?",
    e.poster_iid AS "poster_iid?",e.backdrop_iid AS "backdrop_iid?",
    e.theme_color AS "theme_color?",
    e.available_seasons AS "available_seasons?",
    e.number_of_seasons AS "number_of_seasons?"
FROM requested r
-- Keep each demand item a typed point lookup even before refresh statistics
-- catch up. The published (kind,media_id,generation) identifies one row;
-- LIMIT prevents flattening this into a scan of the authorized library scope.
LEFT JOIN LATERAL (
    SELECT e.* FROM catalog_index_entries e
    JOIN catalog_index_ready ready ON ready.library_id=e.library_id AND ready.storage_generation=e.generation
    WHERE e.kind=r.kind AND e.media_id=r.media_id
        AND e.library_id=ANY($3::uuid[])
    LIMIT 1
) e ON true
ORDER BY r.position

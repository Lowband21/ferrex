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
    e.number_of_seasons AS "number_of_seasons?",
    e.runtime AS "runtime?",e.rating AS "rating?",
    CASE WHEN length(e.content_rating) <= 16 THEN e.content_rating END AS "content_rating?",
    e.resolution AS "resolution?",e.bitrate AS "bitrate?",e.file_size AS "file_size?",
    -- The filter projection stores lowercase names. Use only the first two
    -- bounded names in the same point lookup, without reading a snapshot.
    ARRAY(SELECT CASE g WHEN 'tv movie' THEN 'TV Movie' ELSE initcap(g) END
          FROM unnest(e.genres[1:2]) g WHERE octet_length(g) BETWEEN 1 AND 48) AS "genres!"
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

-- Only the requested edition, already present in the authorized catalog.
-- Keep provider order from a snapshot. The legacy tables have no rank.
-- A newer empty snapshot supersedes any remaining legacy recommendations.
WITH snapshot AS MATERIALIZED (
    SELECT payload FROM media_metadata_snapshots
    WHERE media_kind = $1::text AND media_id = $2
), lists AS (
    SELECT n, refs
    FROM snapshot CROSS JOIN LATERAL (VALUES
        (1, payload->'recommendations'), (2, payload->'similar')
    ) AS lists_in(n, refs)
), refs AS (
    SELECT n, provider_rank, ref->>'tmdb_id' AS provider
    FROM lists CROSS JOIN LATERAL jsonb_array_elements(
        CASE WHEN jsonb_typeof(refs) = 'array' THEN refs ELSE '[]' END
    ) WITH ORDINALITY AS e(ref, provider_rank)
    WHERE jsonb_typeof(ref->'tmdb_id') = 'number'
    UNION ALL
    SELECT n, id, id::text
    FROM (
        SELECT 1, recommended_tmdb_id FROM movie_recommendations WHERE $1 = 'movie' AND movie_id = $2
        UNION ALL
        SELECT 2, similar_tmdb_id FROM movie_similar WHERE $1 = 'movie' AND movie_id = $2
        UNION ALL
        SELECT 1, recommended_tmdb_id FROM series_recommendations WHERE $1 = 'series' AND series_id = $2
        UNION ALL
        SELECT 2, similar_tmdb_id FROM series_similar WHERE $1 = 'series' AND series_id = $2
    ) AS legacy(n, id)
    WHERE NOT EXISTS (SELECT 1 FROM snapshot)
)
SELECT provider AS "provider!" FROM refs
WHERE provider ~ '^[1-9][0-9]{0,18}$'
GROUP BY provider
ORDER BY min(n), min(provider_rank), provider COLLATE "C"
LIMIT 256

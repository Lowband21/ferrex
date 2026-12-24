-- Read explicit channel overrides in one batch. Use the image service's
-- permission predicate before disclosing an IID, crop or source category.
-- No membership evaluation, forecast or automatic artwork lookup is needed.
WITH selected AS MATERIALIZED (
    SELECT c.id, v.wide, v.art, (v.art->>'iid')::uuid AS iid
    FROM readable_channels c
    CROSS JOIN LATERAL (VALUES (false,c.artwork->'poster'),(true,c.artwork->'backdrop')) v(wide,art)
    WHERE c.owner_id=$1 AND c.id=ANY($2::uuid[]) AND c.artwork<>'{}'::jsonb
      AND v.art->>'iid' IS NOT NULL AND v.art->>'origin' IN ('selected','uploaded')
), authorized AS MATERIALIZED (
    SELECT * FROM selected WHERE content_account_can_read_image($1, iid)
)
SELECT a.id AS "id!", a.wide AS "wide!", a.art AS "art!",
       (u.iid IS NOT NULL) AS "attached!",
       v.image_variant AS "variant?: ImageVariant"
FROM authorized a LEFT JOIN artwork_uploads u ON u.iid=a.iid
    AND (u.channel_id IS NOT NULL OR u.collection_id IS NOT NULL)
LEFT JOIN tmdb_image_variants v ON v.id=a.iid

-- Resolve all supplied names under one statement snapshot. Never send actor
-- lists, full snapshots, or watch history to the planner to resolve names.
WITH wanted AS (
    SELECT field, lower(trim(label)) AS label, ordinal
    FROM unnest($2::text[], $3::text[]) WITH ORDINALITY AS w(field, label, ordinal)
), visible(kind, id) AS MATERIALIZED (
    SELECT 'movie', m.id
    FROM movie_references m JOIN media_files f ON f.id=m.file_id AND f.library_id=m.library_id
    WHERE m.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
    UNION ALL
    SELECT 'series', s.id FROM series s WHERE s.library_id=ANY($1) AND EXISTS (
        SELECT 1 FROM episode_references e JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id
        WHERE e.series_id=s.id AND f.is_available AND f.tombstoned_at IS NULL
    )
    UNION ALL
    SELECT 'episode', e.id FROM episode_references e JOIN series s ON s.id=e.series_id
    JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id
    WHERE s.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
      AND EXISTS (SELECT 1 FROM wanted WHERE field='person')
)
-- Hydration writes the normalized credit index with the snapshot, including guests.
SELECT w.ordinal AS "ordinal!", to_jsonb(p.tmdb_id) AS "entity!"
FROM wanted w JOIN persons p ON w.field='person' AND lower(trim(p.name))=w.label
JOIN media_credit_entries c ON c.person_tmdb_id=p.tmdb_id AND c.person_id=p.id
JOIN visible v ON (v.kind,v.id)=(c.media_kind,c.media_id)
UNION
-- Older snapshots without a credit index and non-person entities.
SELECT w.ordinal, item->'id'
FROM (SELECT DISTINCT field FROM wanted) fields
JOIN visible v ON CASE fields.field
    WHEN 'person' THEN NOT EXISTS (
        SELECT 1 FROM media_credit_entries c WHERE (c.media_kind,c.media_id)=(v.kind,v.id)
    )
    WHEN 'collection' THEN v.kind='movie'
    WHEN 'networks' THEN v.kind='series'
    ELSE v.kind<>'episode'
END
JOIN media_metadata_snapshots s ON (s.media_kind,s.media_id)=(v.kind,v.id)
CROSS JOIN LATERAL jsonb_array_elements(CASE
    WHEN fields.field='person' THEN
        coalesce(s.payload->'cast','[]') || coalesce(s.payload->'crew','[]') || coalesce(s.payload->'guest_stars','[]')
    WHEN fields.field='collection' THEN jsonb_build_array(s.payload->'collection')
    WHEN jsonb_typeof(s.payload->fields.field)='array' THEN s.payload->fields.field
    ELSE '[]'::jsonb
END) item
JOIN wanted w ON w.field=fields.field AND lower(trim(item->>'name'))=w.label
WHERE item->'id' IS NOT NULL

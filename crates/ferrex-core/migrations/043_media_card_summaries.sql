-- Add presentation artwork to the shared scalar projection. Historical 042
-- stays immutable. Snapshot presence, including explicit nulls, is authoritative.
ALTER TABLE catalog_index_entries ADD COLUMN poster_iid uuid;
ALTER TABLE catalog_index_entries ADD COLUMN backdrop_iid uuid;
CREATE FUNCTION catalog_index_uuid(value text) RETURNS uuid LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN RETURN value::uuid; EXCEPTION WHEN invalid_text_representation THEN RETURN NULL; END $$;
CREATE OR REPLACE VIEW catalog_index_source AS
SELECT 'movie'::text kind,mr.id media_id,mr.library_id,mr.title,lower(mr.title) title_key,
    (CASE WHEN snap.media_id IS NOT NULL THEN snap.payload->>'overview' ELSE mm.overview END) overview,
    mf.discovered_at,mf.created_at,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_date(snap.payload->>'release_date') ELSE mm.release_date END) release_date,
    extract(year FROM (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_date(snap.payload->>'release_date') ELSE mm.release_date END))::integer release_year,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_number(snap.payload->>'vote_average') ELSE mm.vote_average END) rating,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_number(snap.payload->>'runtime')::bigint ELSE mm.runtime END) runtime,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_number(snap.payload->>'popularity') ELSE mm.popularity END) popularity,
    catalog_index_number(mf.technical_metadata->>'bitrate')::bigint bitrate,
    mf.file_size::bigint file_size,
    nullif(trim((CASE WHEN snap.media_id IS NOT NULL THEN snap.payload->>'content_rating' ELSE mm.primary_certification END)),'') content_rating,
    catalog_index_number(mf.technical_metadata->>'height')::integer resolution,
    ARRAY(SELECT DISTINCT lower(g) FROM (
        SELECT name g FROM movie_genres WHERE movie_id=mr.id AND snap.media_id IS NULL
        UNION ALL SELECT value->>'name' FROM jsonb_array_elements(CASE WHEN jsonb_typeof(snap.payload->'genres')='array' THEN snap.payload->'genres' ELSE '[]'::jsonb END)
    ) gs WHERE g IS NOT NULL ORDER BY lower(g)) genres,
    ARRAY[mr.id] watch_ids,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_poster_iid') ELSE mm.primary_poster_image_id END) poster_iid,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE mm.primary_backdrop_image_id END) backdrop_iid
FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id
LEFT JOIN media_metadata_snapshots snap ON snap.media_kind='movie' AND snap.media_id=mr.id
WHERE mf.is_available AND mf.tombstoned_at IS NULL
UNION ALL
SELECT 'series',s.id,s.library_id,s.title,lower(s.title),(CASE WHEN snap.media_id IS NOT NULL THEN snap.payload->>'overview' ELSE sm.overview END),
    s.discovered_at,s.created_at,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_date(snap.payload->>'first_air_date') ELSE sm.first_air_date END),
    extract(year FROM (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_date(snap.payload->>'first_air_date') ELSE sm.first_air_date END))::integer,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_number(snap.payload->>'vote_average') ELSE sm.vote_average END),
    NULL::bigint,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_number(snap.payload->>'popularity') ELSE sm.popularity END),
    NULL::bigint,facts.file_size,
    nullif(trim((CASE WHEN snap.media_id IS NOT NULL THEN snap.payload->>'content_rating' ELSE sm.primary_content_rating END)),''),facts.resolution,
    ARRAY(SELECT DISTINCT lower(g) FROM (
        SELECT name g FROM series_genres WHERE series_id=s.id AND snap.media_id IS NULL
        UNION ALL SELECT value->>'name' FROM jsonb_array_elements(CASE WHEN jsonb_typeof(snap.payload->'genres')='array' THEN snap.payload->'genres' ELSE '[]'::jsonb END)
    ) gs WHERE g IS NOT NULL ORDER BY lower(g)),facts.watch_ids,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_poster_iid') ELSE sm.primary_poster_image_id END),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE sm.primary_backdrop_image_id END)
FROM series s LEFT JOIN series_metadata sm ON sm.series_id=s.id
LEFT JOIN media_metadata_snapshots snap ON snap.media_kind='series' AND snap.media_id=s.id
JOIN LATERAL (
    SELECT sum(mf.file_size)::bigint file_size,
        max(catalog_index_number(mf.technical_metadata->>'height'))::integer resolution,
        array_agg(er.id ORDER BY er.id) watch_ids
    FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
    WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL
    HAVING count(*)>0
) facts ON true;

-- Existing prepare/invalidation functions now publish the extended row shape.
-- Retire old stamps and refresh each preexisting library lazily on first demand.
UPDATE catalog_index_state SET sequence=sequence+1;
INSERT INTO catalog_index_dirty(library_id,generation)
SELECT l.id,s.sequence FROM libraries l CROSS JOIN catalog_index_state s
ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation;

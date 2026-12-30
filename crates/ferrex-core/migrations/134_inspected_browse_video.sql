-- Browse, the reference archives and playback read the same inspection.
-- The legacy scan payload remains the fallback for uninspected files. Do
-- not rewrite media_files (including its mtime) or copy tracks/keyframes
-- into the catalog. Quick inspections have video facts before the optional
-- full keyframe pass finishes.
CREATE FUNCTION ferrex.browse_video_metadata(
    legacy jsonb, bytes bigint, modified_ms bigint,
    source_bytes bigint, source_ms bigint, version integer, facts jsonb
) RETURNS jsonb LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE AS $$
DECLARE
    picture record;
    rate double precision;
    seconds double precision;
BEGIN
    -- FACTS_VERSION in ferrex_transcode::inspect. An older scan can lack
    -- an mtime, but a known mismatch always disqualifies the inspection.
    IF facts IS NULL OR version IS DISTINCT FROM 2 OR bytes <= 0
       OR source_bytes IS DISTINCT FROM bytes
       OR (coalesce(modified_ms, 0) <> 0 AND source_ms IS DISTINCT FROM modified_ms)
    THEN RETURN legacy; END IF;

    -- MediaFacts::main_video: prefer a default stream, then the largest
    -- picture, then the lowest stream index. Cover art is absent by design.
    SELECT * INTO picture FROM (
        SELECT ferrex.catalog_index_number(t->>'width') w,
               ferrex.catalog_index_number(t->>'height') h,
               ferrex.catalog_index_number(t->>'bit_rate') bps,
               t->'default' = 'true'::jsonb AS preferred,
               ferrex.catalog_index_number(t->>'index') AS track
        FROM jsonb_array_elements(CASE WHEN jsonb_typeof(facts->'video')='array'
            THEN facts->'video' ELSE '[]'::jsonb END) AS t
    ) v WHERE h BETWEEN 1 AND 2147483647 AND w BETWEEN 1 AND 2147483647
    ORDER BY coalesce(preferred, false) DESC, w*h DESC, track
    LIMIT 1;
    IF NOT FOUND THEN RETURN legacy; END IF;

    -- The sort is bits/second for the whole file. Some containers have no
    -- declared rate. Use the measured bytes and duration, then the stream.
    rate := ferrex.catalog_index_number(facts->>'bit_rate');
    IF rate IS NULL OR rate NOT BETWEEN 1 AND 9e18 THEN
        seconds := ferrex.catalog_index_number(facts->>'duration');
        rate := CASE WHEN seconds > 0 THEN round(bytes::double precision * 8 / seconds) END;
        IF rate IS NULL OR rate NOT BETWEEN 1 AND 9e18 THEN rate := picture.bps; END IF;
    END IF;
    RETURN (CASE WHEN jsonb_typeof(legacy)='object' THEN legacy ELSE '{}'::jsonb END)
        || jsonb_strip_nulls(jsonb_build_object(
            'file_size', bytes, 'width', picture.w::integer, 'height', picture.h::integer,
            'bitrate', CASE WHEN rate BETWEEN 1 AND 9e18 THEN rate::bigint END));
END $$;

-- A single indexed join during projection or reference hydration. Warm
-- card and sort reads continue to use catalog_index_entries alone.
CREATE VIEW ferrex.browse_video_files AS
SELECT f.id, f.library_id, f.file_path, f.filename, f.file_size, f.discovered_at,
       f.created_at, f.is_available, f.tombstoned_at,
       ferrex.browse_video_metadata(f.technical_metadata, f.file_size, f.fingerprint_mtime_ms,
           i.source_size, i.source_modified_ms, i.facts_version, i.facts) AS technical_metadata
FROM ferrex.media_files f
LEFT JOIN ferrex.media_inspections i ON i.media_file_id=f.id;

-- Retain the column order of 047. For a series, both video figures describe
-- the highest available value among the episodes, while size remains a sum.
CREATE OR REPLACE VIEW ferrex.catalog_index_source AS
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
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE mm.primary_backdrop_image_id END) backdrop_iid,
    mr.theme_color,
    NULL::integer available_seasons,
    NULL::integer number_of_seasons,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_home_date(snap.payload->>'release_date') ELSE mm.release_date END) home_release_date
FROM movie_references mr JOIN ferrex.browse_video_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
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
    facts.bitrate,facts.file_size,
    nullif(trim((CASE WHEN snap.media_id IS NOT NULL THEN snap.payload->>'content_rating' ELSE sm.primary_content_rating END)),''),facts.resolution,
    ARRAY(SELECT DISTINCT lower(g) FROM (
        SELECT name g FROM series_genres WHERE series_id=s.id AND snap.media_id IS NULL
        UNION ALL SELECT value->>'name' FROM jsonb_array_elements(CASE WHEN jsonb_typeof(snap.payload->'genres')='array' THEN snap.payload->'genres' ELSE '[]'::jsonb END)
    ) gs WHERE g IS NOT NULL ORDER BY lower(g)),facts.watch_ids,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_poster_iid') ELSE sm.primary_poster_image_id END),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE sm.primary_backdrop_image_id END),
    s.theme_color,
    (SELECT catalog_index_u16(count(*)::text) FROM season_references sr WHERE sr.series_id=s.id AND sr.library_id=s.library_id),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_u16(snap.payload->>'number_of_seasons') ELSE catalog_index_u16(sm.number_of_seasons::text) END),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_home_date(snap.payload->>'first_air_date') ELSE sm.first_air_date END)
FROM series s LEFT JOIN series_metadata sm ON sm.series_id=s.id
LEFT JOIN media_metadata_snapshots snap ON snap.media_kind='series' AND snap.media_id=s.id
JOIN LATERAL (
    SELECT sum(mf.file_size)::bigint file_size,
        max(catalog_index_number(mf.technical_metadata->>'bitrate'))::bigint bitrate,
        max(catalog_index_number(mf.technical_metadata->>'height'))::integer resolution,
        array_agg(er.id ORDER BY er.id) watch_ids
    FROM episode_references er JOIN ferrex.browse_video_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
    WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL
    HAVING count(*)>0
) facts ON true;

-- Catalog work is journaled by typed title, not file. A single file can
-- represent several episodes. Rebuild only the affected archives and rows,
-- including when updating an already warm or partially staged library.
CREATE FUNCTION ferrex.browse_video_changed(files uuid[])
RETURNS void LANGUAGE sql AS $$
    WITH owners AS MATERIALIZED (
        SELECT m.library_id, 'movie'::text kind, m.id media_id, m.batch_id::text archive_key
        FROM ferrex.movie_references m WHERE m.file_id = ANY(files)
        UNION
        SELECT s.library_id, 'series', s.id, s.id::text
        FROM ferrex.episode_references e JOIN ferrex.series s ON s.id=e.series_id
        WHERE e.file_id = ANY(files)
    ), revision AS (
        UPDATE ferrex.catalog_index_state SET sequence=sequence+1
        WHERE EXISTS (SELECT FROM owners) RETURNING sequence
    ), archives AS (
        INSERT INTO ferrex.archive_publications(library_id,kind,archive_key)
        SELECT DISTINCT library_id,kind,archive_key FROM owners
        WHERE archive_key IS NOT NULL ORDER BY library_id,kind,archive_key
        ON CONFLICT(library_id,kind,archive_key) DO UPDATE
        SET source_revision=nextval('ferrex.archive_source_revision'),payload=NULL
    ), journal AS (
        INSERT INTO ferrex.catalog_index_journal(library_id,kind,media_id,revision)
        SELECT o.library_id,o.kind,o.media_id,r.sequence FROM owners o CROSS JOIN revision r
        ORDER BY o.library_id,o.kind,o.media_id
        ON CONFLICT(library_id,kind,media_id) DO UPDATE SET revision=EXCLUDED.revision
    )
    INSERT INTO ferrex.catalog_index_dirty(library_id,source_revision)
    SELECT DISTINCT o.library_id,r.sequence FROM owners o CROSS JOIN revision r ORDER BY o.library_id
    ON CONFLICT(library_id) DO UPDATE SET source_revision=EXCLUDED.source_revision;
$$;

-- Match the catalog-before-source lock order of 060. A keyframe-only or
-- audio-only refresh must not disturb the user's applied Browse order.
CREATE TRIGGER zz_catalog_archive_writer_fence
BEFORE INSERT OR UPDATE OF media_file_id,source_size,source_modified_ms,facts_version,facts OR DELETE
ON ferrex.media_inspections
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_archive_writer_fence();

CREATE FUNCTION ferrex.browse_inspection_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    f record;
    before_video jsonb;
    after_video jsonb;
BEGIN
    IF TG_OP='UPDATE' AND OLD.media_file_id IS DISTINCT FROM NEW.media_file_id THEN
        PERFORM ferrex.browse_video_changed(ARRAY[OLD.media_file_id,NEW.media_file_id]);
        RETURN NULL;
    END IF;
    SELECT id,technical_metadata,file_size,fingerprint_mtime_ms INTO f
    FROM ferrex.media_files
    WHERE id=coalesce(NEW.media_file_id, OLD.media_file_id);
    IF NOT FOUND THEN RETURN NULL; END IF;
    before_video := ferrex.browse_video_metadata(f.technical_metadata,f.file_size,f.fingerprint_mtime_ms,
        OLD.source_size,OLD.source_modified_ms,OLD.facts_version,OLD.facts);
    after_video := ferrex.browse_video_metadata(f.technical_metadata,f.file_size,f.fingerprint_mtime_ms,
        NEW.source_size,NEW.source_modified_ms,NEW.facts_version,NEW.facts);
    IF before_video IS DISTINCT FROM after_video THEN
        PERFORM ferrex.browse_video_changed(ARRAY[f.id]);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER browse_inspection_changed
AFTER INSERT OR UPDATE OF media_file_id,source_size,source_modified_ms,facts_version,facts OR DELETE
ON ferrex.media_inspections FOR EACH ROW EXECUTE FUNCTION ferrex.browse_inspection_changed();

-- A scan can catch up with an inspection, or replace a file with one of
-- the same length. File size changes already invalidate the index in 049.
CREATE FUNCTION ferrex.browse_video_stamp_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE i record;
BEGIN
    SELECT source_size,source_modified_ms,facts_version,facts INTO i
    FROM ferrex.media_inspections WHERE media_file_id=NEW.id;
    IF FOUND AND ferrex.browse_video_metadata(NEW.technical_metadata,NEW.file_size,OLD.fingerprint_mtime_ms,
            i.source_size,i.source_modified_ms,i.facts_version,i.facts)
        IS DISTINCT FROM ferrex.browse_video_metadata(NEW.technical_metadata,NEW.file_size,NEW.fingerprint_mtime_ms,
            i.source_size,i.source_modified_ms,i.facts_version,i.facts)
    THEN PERFORM ferrex.browse_video_changed(ARRAY[NEW.id]); END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER browse_video_stamp_changed AFTER UPDATE OF fingerprint_mtime_ms ON ferrex.media_files
FOR EACH ROW WHEN (NEW.file_size=OLD.file_size AND NEW.fingerprint_mtime_ms IS DISTINCT FROM OLD.fingerprint_mtime_ms)
EXECUTE FUNCTION ferrex.browse_video_stamp_changed();

-- Existing successful inspections are enough. No scan, media I/O or new
-- inspection jobs are needed to repair previously published results.
SELECT ferrex.browse_video_changed(ARRAY(
    SELECT i.media_file_id FROM ferrex.media_inspections i
    WHERE i.facts_version=2 AND i.facts IS NOT NULL
    UNION
    SELECT f.id FROM ferrex.media_files f
    WHERE f.media_type='episode' AND ferrex.catalog_index_number(f.technical_metadata->>'bitrate')>0
));

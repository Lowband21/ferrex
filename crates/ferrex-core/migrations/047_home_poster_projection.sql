-- Add bounded native poster scalars without changing historical migrations.
-- Generic Browse retains release_date; corrected Home Recent uses its own
-- strict calendar-date scalar. Native reference colors remain authoritative.
ALTER TABLE catalog_index_entries ADD COLUMN theme_color text;
ALTER TABLE catalog_index_entries ADD COLUMN available_seasons integer;
ALTER TABLE catalog_index_entries ADD COLUMN number_of_seasons integer;
ALTER TABLE catalog_index_entries ADD COLUMN home_release_date date;
CREATE FUNCTION catalog_index_u16(value text) RETURNS integer LANGUAGE sql IMMUTABLE AS $$
SELECT CASE WHEN value ~ '^[0-9]{1,5}$' THEN CASE WHEN value::integer<=65535 THEN value::integer END END
$$;
CREATE FUNCTION catalog_index_home_date(value text) RETURNS date LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE parsed date;
BEGIN
    IF value IS NULL OR value !~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' THEN RETURN NULL; END IF;
    parsed := value::date;
    IF to_char(parsed,'YYYY-MM-DD')<>value THEN RETURN NULL; END IF;
    RETURN parsed;
EXCEPTION WHEN datetime_field_overflow OR invalid_datetime_format THEN RETURN NULL;
END $$;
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
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE mm.primary_backdrop_image_id END) backdrop_iid,
    mr.theme_color,
    NULL::integer available_seasons,
    NULL::integer number_of_seasons,
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_home_date(snap.payload->>'release_date') ELSE mm.release_date END) home_release_date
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
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_uuid(snap.payload->>'primary_backdrop_iid') ELSE sm.primary_backdrop_image_id END),
    s.theme_color,
    (SELECT catalog_index_u16(count(*)::text) FROM season_references sr WHERE sr.series_id=s.id AND sr.library_id=s.library_id),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_u16(snap.payload->>'number_of_seasons') ELSE catalog_index_u16(sm.number_of_seasons::text) END),
    (CASE WHEN snap.media_id IS NOT NULL THEN catalog_index_home_date(snap.payload->>'first_air_date') ELSE sm.first_air_date END)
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


CREATE OR REPLACE FUNCTION catalog_index_snapshot_fields(payload jsonb,kind text) RETURNS jsonb
LANGUAGE sql IMMUTABLE AS $$
SELECT jsonb_build_array(
    payload->>'overview',
    catalog_index_date(payload->>CASE kind WHEN 'movie' THEN 'release_date' ELSE 'first_air_date' END),
    catalog_index_number(payload->>'vote_average'),
    CASE kind WHEN 'movie' THEN catalog_index_number(payload->>'runtime')::bigint END,
    catalog_index_number(payload->>'popularity'),
    nullif(trim(payload->>'content_rating'),''),
    ARRAY(SELECT DISTINCT lower(value->>'name') FROM jsonb_array_elements(
        CASE WHEN jsonb_typeof(payload->'genres')='array' THEN payload->'genres' ELSE '[]'::jsonb END
    ) WHERE value->>'name' IS NOT NULL ORDER BY lower(value->>'name')),
    catalog_index_uuid(payload->>'primary_poster_iid'),
    catalog_index_uuid(payload->>'primary_backdrop_iid'),
    CASE kind WHEN 'series' THEN catalog_index_u16(payload->>'number_of_seasons') END,
    catalog_index_home_date(payload->>CASE kind WHEN 'movie' THEN 'release_date' ELSE 'first_air_date' END))
$$;

CREATE OR REPLACE FUNCTION catalog_index_invalidate() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE fields text; predicate text := ''; changed text; owners text;
BEGIN
    CASE TG_TABLE_NAME
    WHEN 'libraries' THEN
        fields := 'r.id';
        owners := 'SELECT id library_id,NULL::text kind,NULL::uuid media_id FROM changed';
    WHEN 'movie_references' THEN
        fields := 'r.id,r.library_id,r.file_id,r.title,r.theme_color';
        owners := 'SELECT library_id,''movie''::text kind,id media_id FROM changed';
    WHEN 'series' THEN
        fields := 'r.id,r.library_id,r.title,r.discovered_at,r.created_at,r.theme_color';
        owners := 'SELECT library_id,''series''::text kind,id media_id FROM changed';
    WHEN 'season_references' THEN
        fields := 'r.id,r.series_id,r.library_id';
        owners := 'SELECT library_id,''series''::text kind,series_id media_id FROM changed';
    WHEN 'media_files' THEN
        fields := 'r.id,r.library_id,r.media_id,r.media_type,r.is_available,r.tombstoned_at,r.discovered_at,r.created_at,r.file_size,
            catalog_index_number(r.technical_metadata->>''height'')::integer height,
            catalog_index_number(r.technical_metadata->>''bitrate'')::bigint bitrate';
        owners := 'SELECT library_id,''movie''::text kind,media_id FROM changed WHERE media_type=''movie''
            UNION SELECT mr.library_id,''movie'',mr.id FROM changed f JOIN movie_references mr ON mr.file_id=f.id
            UNION SELECT s.library_id,''series'',s.id FROM changed f JOIN episode_references er ON er.file_id=f.id JOIN series s ON s.id=er.series_id';
    WHEN 'episode_references' THEN
        fields := 'r.id,r.series_id,r.file_id';
        owners := 'SELECT s.library_id,''series''::text kind,s.id media_id FROM changed r JOIN series s ON s.id=r.series_id';
    WHEN 'movie_metadata' THEN
        fields := 'r.movie_id,r.library_id,r.overview,r.release_date,r.vote_average,r.runtime,r.popularity,
            nullif(trim(r.primary_certification),'''') content_rating,r.primary_poster_image_id,r.primary_backdrop_image_id';
        predicate := ' WHERE NOT EXISTS(SELECT 1 FROM media_metadata_snapshots snap WHERE snap.media_kind=''movie'' AND snap.media_id=r.movie_id)';
        owners := 'SELECT library_id,''movie''::text kind,movie_id media_id FROM changed';
    WHEN 'series_metadata' THEN
        fields := 'r.series_id,r.overview,r.first_air_date,r.vote_average,r.popularity,
            nullif(trim(r.primary_content_rating),'''') content_rating,r.primary_poster_image_id,r.primary_backdrop_image_id,
            catalog_index_u16(r.number_of_seasons::text) number_of_seasons';
        predicate := ' WHERE NOT EXISTS(SELECT 1 FROM media_metadata_snapshots snap WHERE snap.media_kind=''series'' AND snap.media_id=r.series_id)';
        owners := 'SELECT s.library_id,''series''::text kind,s.id media_id FROM changed r JOIN series s ON s.id=r.series_id';
    WHEN 'movie_genres' THEN
        fields := 'r.movie_id,r.library_id,lower(r.name) name';
        predicate := ' WHERE NOT EXISTS(SELECT 1 FROM media_metadata_snapshots snap WHERE snap.media_kind=''movie'' AND snap.media_id=r.movie_id)';
        owners := 'SELECT library_id,''movie''::text kind,movie_id media_id FROM changed';
    WHEN 'series_genres' THEN
        fields := 'r.series_id,lower(r.name) name';
        predicate := ' WHERE NOT EXISTS(SELECT 1 FROM media_metadata_snapshots snap WHERE snap.media_kind=''series'' AND snap.media_id=r.series_id)';
        owners := 'SELECT s.library_id,''series''::text kind,s.id media_id FROM changed r JOIN series s ON s.id=r.series_id';
    WHEN 'media_metadata_snapshots' THEN
        fields := 'r.media_kind,r.media_id,catalog_index_snapshot_fields(r.payload,r.media_kind) facts';
        predicate := ' WHERE r.media_kind IN (''movie'',''series'')';
        owners := 'SELECT mr.library_id,''movie''::text kind,mr.id media_id FROM changed r JOIN movie_references mr ON r.media_kind=''movie'' AND mr.id=r.media_id
            UNION SELECT s.library_id,''series'',s.id FROM changed r JOIN series s ON r.media_kind=''series'' AND s.id=r.media_id';
    ELSE
        RAISE EXCEPTION 'unsupported catalog source %',TG_TABLE_NAME;
    END CASE;
    changed := CASE TG_OP
        WHEN 'INSERT' THEN 'SELECT '||fields||' FROM new_rows r'||predicate
        WHEN 'DELETE' THEN 'SELECT '||fields||' FROM old_rows r'||predicate
        ELSE 'WITH old_projected AS MATERIALIZED(SELECT '||fields||' FROM old_rows r'||predicate||'),
                   new_projected AS MATERIALIZED(SELECT '||fields||' FROM new_rows r'||predicate||')
              (SELECT * FROM old_projected EXCEPT SELECT * FROM new_projected)
              UNION (SELECT * FROM new_projected EXCEPT SELECT * FROM old_projected)'
    END;
    -- The revision CTE obtains catalog before journal/dirty row locks. No source
    -- locks or provider work are introduced by projection maintenance.
    EXECUTE 'WITH changed AS MATERIALIZED('||changed||'), owners AS MATERIALIZED('||owners||'),
        revision AS (
            UPDATE catalog_index_state SET sequence=sequence+1 WHERE EXISTS(SELECT 1 FROM owners) RETURNING sequence
        ), journal AS (
            INSERT INTO catalog_index_journal(library_id,kind,media_id,revision)
            SELECT DISTINCT o.library_id,o.kind,o.media_id,r.sequence FROM owners o CROSS JOIN revision r
            WHERE o.kind IS NOT NULL ORDER BY o.library_id,o.kind,o.media_id
            ON CONFLICT(library_id,kind,media_id) DO UPDATE SET revision=EXCLUDED.revision
        )
        INSERT INTO catalog_index_dirty(library_id,generation)
        SELECT DISTINCT o.library_id,r.sequence FROM owners o CROSS JOIN revision r ORDER BY o.library_id
        ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation';
    RETURN NULL;
END $$;

-- Local season-reference count is the existing native bundle caption source.
CREATE TRIGGER catalog_index_seasons_insert AFTER INSERT ON season_references REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate();
CREATE TRIGGER catalog_index_seasons_update AFTER UPDATE ON season_references REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate();
CREATE TRIGGER catalog_index_seasons_delete AFTER DELETE ON season_references REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate();

-- A pre047 ready or retained stage has no poster scalars. Force one fresh
-- extraction after schema adoption; ordinary updates retain bounded catch-up.
DELETE FROM catalog_index_ready;
DELETE FROM catalog_index_staging;
WITH revision AS (UPDATE catalog_index_state SET sequence=sequence+1 RETURNING sequence)
INSERT INTO catalog_index_dirty(library_id,generation)
SELECT l.id,r.sequence FROM libraries l CROSS JOIN revision r
ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation;

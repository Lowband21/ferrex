-- Additive repair: retain 042/043/045 checksums for already installed ledgers.
CREATE TABLE catalog_index_journal (
    library_id uuid NOT NULL,
    kind text NOT NULL CHECK(kind IN ('movie','series')),
    media_id uuid NOT NULL,
    revision bigint NOT NULL,
    PRIMARY KEY(library_id,kind,media_id)
);
CREATE INDEX catalog_index_journal_revision ON catalog_index_journal(library_id,revision,kind,media_id);
-- Library membership also changes content_access_server in the historical
-- AFTER trigger. Take that authority lock before catalog invalidation/cascades,
-- matching indexed Save and prepared reads instead of upgrading it afterwards.
CREATE FUNCTION catalog_index_library_authority_fence() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM singleton FROM content_access_server FOR UPDATE;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_index_library_authority_fence BEFORE INSERT OR DELETE ON libraries
FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_library_authority_fence();
CREATE TABLE catalog_index_staging (
    library_id uuid PRIMARY KEY,
    generation bigint NOT NULL,
    -- A full extraction covers this source snapshot. Scalar copies cover only
    -- their published base, so use -1 and patch every captured journal record.
    snapshot_sequence bigint NOT NULL
);
-- A typed identity may move between owners while both generations are staged.
ALTER TABLE catalog_index_entries DROP CONSTRAINT catalog_index_entries_pkey;
ALTER TABLE catalog_index_entries ADD PRIMARY KEY(kind,media_id,library_id,generation);

CREATE FUNCTION catalog_index_snapshot_fields(payload jsonb,kind text) RETURNS jsonb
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
    catalog_index_uuid(payload->>'primary_backdrop_iid'))
$$;

-- Compare only projection inputs. Transition rows preserve every old owner,
-- including A -> B -> C moves, cascaded deletes and typed UUID collisions.
CREATE OR REPLACE FUNCTION catalog_index_invalidate() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE fields text; predicate text := ''; changed text; owners text;
BEGIN
    CASE TG_TABLE_NAME
    WHEN 'libraries' THEN
        fields := 'r.id';
        owners := 'SELECT id library_id,NULL::text kind,NULL::uuid media_id FROM changed';
    WHEN 'movie_references' THEN
        fields := 'r.id,r.library_id,r.file_id,r.title';
        owners := 'SELECT library_id,''movie''::text kind,id media_id FROM changed';
    WHEN 'series' THEN
        fields := 'r.id,r.library_id,r.title,r.discovered_at,r.created_at';
        owners := 'SELECT library_id,''series''::text kind,id media_id FROM changed';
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
            nullif(trim(r.primary_content_rating),'''') content_rating,r.primary_poster_image_id,r.primary_backdrop_image_id';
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

-- Rebuild once when adopting the repair; subsequent source changes are typed.
WITH revision AS (UPDATE catalog_index_state SET sequence=sequence+1 RETURNING sequence)
INSERT INTO catalog_index_dirty(library_id,generation)
SELECT l.id,r.sequence FROM libraries l CROSS JOIN revision r
ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation;
DELETE FROM catalog_index_ready;

CREATE OR REPLACE FUNCTION catalog_index_prepare(scope uuid[]) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE revision bigint;
BEGIN
    -- Callers lock account/grant authority before catalog, then watch sequence.
    SELECT sequence INTO revision FROM catalog_index_state FOR SHARE;
    IF EXISTS (
        SELECT 1 FROM unnest(scope) s(library_id)
        LEFT JOIN catalog_index_ready r USING(library_id)
        LEFT JOIN catalog_index_dirty d USING(library_id)
        WHERE r.library_id IS NULL OR d.library_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'catalog_index_preparing' USING ERRCODE='P0001';
    END IF;
    RETURN revision;
END $$;

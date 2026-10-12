-- Internal publication state. No foreign keys: retain identity history across
-- a library reset that reuses the library UUID and Movie batch numbers.
CREATE SEQUENCE archive_source_revision;
CREATE TABLE archive_publications (
    library_id uuid NOT NULL,
    kind text NOT NULL CHECK(kind IN ('movie','series')),
    archive_key text NOT NULL,
    source_revision bigint NOT NULL DEFAULT nextval('archive_source_revision'),
    published_revision bigint NOT NULL DEFAULT 0,
    version bigint NOT NULL DEFAULT 1 CHECK(version>0),
    content_hash numeric(64),
    payload bytea,
    format_revision integer NOT NULL DEFAULT 0,
    PRIMARY KEY(library_id,kind,archive_key)
);
INSERT INTO archive_publications(library_id,kind,archive_key,version,content_hash)
SELECT library_id,'movie',batch_id::text,version,batch_hash FROM movie_reference_batches;
INSERT INTO archive_publications(library_id,kind,archive_key,version,content_hash)
SELECT s.library_id,'series',s.id::text,coalesce(v.version,1),v.bundle_hash
FROM series s LEFT JOIN series_bundle_versioning v ON v.series_id=s.id;

-- Resolve concrete archive owners, including old ownership on reference moves
-- and deletes. Shared people and images invalidate only their dependent media.
CREATE FUNCTION archive_media_owners(media_kind text, media_id uuid)
RETURNS TABLE(library_id uuid,kind text,archive_key text) LANGUAGE sql STABLE AS $$
    SELECT r.library_id,'movie',r.batch_id::text FROM movie_references r WHERE media_kind='movie' AND r.id=media_id
    UNION SELECT s.library_id,'series',s.id::text FROM series s WHERE media_kind='series' AND s.id=media_id
    UNION SELECT r.library_id,'series',r.series_id::text FROM season_references r WHERE media_kind='season' AND r.id=media_id
    UNION SELECT s.library_id,'series',s.id::text FROM episode_references e JOIN series s ON s.id=e.series_id WHERE media_kind='episode' AND e.id=media_id
$$;
CREATE FUNCTION archive_row_owners(source_table text,r jsonb)
RETURNS TABLE(library_id uuid,kind text,archive_key text) LANGUAGE plpgsql STABLE AS $$
DECLARE person uuid; image uuid; media_kind text; media_id uuid;
BEGIN
    IF source_table='movie_references' THEN
        RETURN QUERY SELECT (r->>'library_id')::uuid,'movie'::text,r->>'batch_id';
    ELSIF source_table IN ('series','season_references') THEN
        RETURN QUERY SELECT (r->>'library_id')::uuid,'series'::text,CASE WHEN source_table='series' THEN r->>'id' ELSE r->>'series_id' END;
    ELSIF source_table='episode_references' THEN
        RETURN QUERY SELECT s.library_id,'series'::text,r->>'series_id' FROM series s WHERE s.id=(r->>'series_id')::uuid;
    ELSIF source_table='media_files' THEN
        RETURN QUERY SELECT * FROM archive_media_owners(r->>'media_type',(r->>'media_id')::uuid);
        RETURN QUERY SELECT m.library_id,'movie'::text,m.batch_id::text FROM movie_references m WHERE m.file_id=(r->>'id')::uuid;
        RETURN QUERY SELECT s.library_id,'series'::text,s.id::text FROM episode_references e JOIN series s ON s.id=e.series_id WHERE e.file_id=(r->>'id')::uuid;
    ELSIF source_table IN ('persons','person_aliases') THEN
        person := (CASE WHEN source_table='persons' THEN r->>'id' ELSE r->>'person_id' END)::uuid;
        RETURN QUERY SELECT o.* FROM (
            SELECT 'movie' k,movie_id id FROM movie_cast WHERE person_id=person
            UNION SELECT 'movie',movie_id FROM movie_crew WHERE person_id=person
            UNION SELECT 'series',series_id FROM series_cast WHERE person_id=person
            UNION SELECT 'series',series_id FROM series_crew WHERE person_id=person
            UNION SELECT 'episode',episode_id FROM episode_cast WHERE person_id=person
            UNION SELECT 'episode',episode_id FROM episode_crew WHERE person_id=person
            UNION SELECT 'episode',episode_id FROM episode_guest_stars WHERE person_id=person
            UNION SELECT c.media_kind,c.media_id FROM media_credit_entries c WHERE c.person_id=person
        ) refs CROSS JOIN LATERAL archive_media_owners(refs.k,refs.id) o;
    ELSIF source_table='tmdb_image_variants' THEN
        image := (r->>'id')::uuid;
        RETURN QUERY SELECT * FROM archive_media_owners(r->>'media_type',(r->>'media_id')::uuid);
        RETURN QUERY SELECT o.* FROM (
            SELECT 'movie' k,movie_id id FROM movie_metadata WHERE primary_poster_image_id=image OR primary_backdrop_image_id=image
            UNION SELECT 'series',series_id FROM series_metadata WHERE primary_poster_image_id=image OR primary_backdrop_image_id=image
            UNION SELECT 'season',season_id FROM season_metadata WHERE primary_poster_image_id=image
            UNION SELECT 'episode',episode_id FROM episode_metadata WHERE primary_thumbnail_image_id=image
            UNION SELECT 'movie',movie_id FROM movie_cast WHERE profile_image_id=image
            UNION SELECT 'series',series_id FROM series_cast WHERE profile_image_id=image
            UNION SELECT 'episode',episode_id FROM episode_cast WHERE profile_image_id=image
            UNION SELECT 'episode',episode_id FROM episode_guest_stars WHERE profile_image_id=image
        ) refs CROSS JOIN LATERAL archive_media_owners(refs.k,refs.id) o;
    ELSE
        IF r ? 'movie_id' THEN media_kind:='movie'; media_id:=(r->>'movie_id')::uuid;
        ELSIF r ? 'series_id' THEN media_kind:='series'; media_id:=(r->>'series_id')::uuid;
        ELSIF r ? 'season_id' THEN media_kind:='season'; media_id:=(r->>'season_id')::uuid;
        ELSIF r ? 'episode_id' THEN media_kind:='episode'; media_id:=(r->>'episode_id')::uuid;
        ELSIF r ? 'media_kind' THEN media_kind:=r->>'media_kind'; media_id:=(r->>'media_id')::uuid;
        ELSE RAISE EXCEPTION 'unmapped archive source %',source_table;
        END IF;
        -- Movie child rows retain their owner after the reference is removed.
        IF media_kind='movie' AND r ? 'batch_id' AND r ? 'library_id' THEN
            RETURN QUERY SELECT (r->>'library_id')::uuid,'movie'::text,r->>'batch_id';
        ELSE
            RETURN QUERY SELECT * FROM archive_media_owners(media_kind,media_id);
        END IF;
    END IF;
END $$;

CREATE FUNCTION archive_source_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE before_row jsonb; after_row jsonb;
BEGIN
    IF TG_OP<>'INSERT' THEN before_row:=to_jsonb(OLD); END IF;
    IF TG_OP<>'DELETE' THEN after_row:=to_jsonb(NEW); END IF;
    -- Maintenance timestamps alone are not part of the serialized reference.
    IF TG_OP='UPDATE' AND before_row-'updated_at' = after_row-'updated_at' THEN RETURN NULL; END IF;
    INSERT INTO archive_publications(library_id,kind,archive_key)
        SELECT DISTINCT o.library_id,o.kind,o.archive_key
        FROM (SELECT before_row r WHERE before_row IS NOT NULL UNION SELECT after_row WHERE after_row IS NOT NULL) rows
        CROSS JOIN LATERAL archive_row_owners(TG_TABLE_NAME,rows.r) o
        ORDER BY o.library_id,o.kind,o.archive_key
        ON CONFLICT(library_id,kind,archive_key) DO UPDATE SET source_revision=nextval('archive_source_revision'),payload=NULL;
    -- Retain the counter/hash history, not obsolete large payloads, on reset.
    RETURN NULL;
END $$;
DO $$ DECLARE source text; BEGIN
    FOREACH source IN ARRAY ARRAY[
        'movie_references','series','season_references','episode_references','media_files',
        'media_metadata_snapshots','media_metadata_coverage','media_credit_entries',
        'movie_metadata','movie_genres','movie_alternative_titles','movie_collection_membership',
        'movie_keywords','movie_production_companies','movie_production_countries','movie_recommendations',
        'movie_release_dates','movie_similar','movie_spoken_languages','movie_translations','movie_videos','movie_cast','movie_crew',
        'series_metadata','series_genres','series_content_ratings','series_episode_groups','series_keywords','series_networks',
        'series_origin_countries','series_production_companies','series_production_countries','series_recommendations',
        'series_similar','series_spoken_languages','series_translations','series_videos','series_cast','series_crew',
        'season_metadata','season_keywords','season_translations','season_videos',
        'episode_metadata','episode_content_ratings','episode_keywords','episode_translations','episode_videos',
        'episode_cast','episode_guest_stars','episode_crew','persons','person_aliases','tmdb_image_variants'
    ] LOOP
        EXECUTE format('CREATE TRIGGER archive_source_changed AFTER INSERT OR UPDATE OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION archive_source_changed()',source);
    END LOOP;
END $$;

-- Match the available-file scope of the existing archive endpoints.
CREATE VIEW archive_eligible AS
    SELECT b.library_id,'movie'::text kind,b.batch_id::text archive_key
    FROM movie_reference_batches b WHERE EXISTS(
        SELECT 1 FROM movie_references r JOIN media_files f ON f.id=r.file_id
        WHERE r.library_id=b.library_id AND r.batch_id=b.batch_id
          AND f.is_available AND f.tombstoned_at IS NULL)
    UNION ALL
    SELECT s.library_id,'series',s.id::text FROM series s WHERE EXISTS(
        SELECT 1 FROM episode_references e JOIN media_files f ON f.id=e.file_id
        WHERE e.series_id=s.id AND f.is_available AND f.tombstoned_at IS NULL);

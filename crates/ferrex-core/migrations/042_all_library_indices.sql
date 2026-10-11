-- Maintained scalar projection for combined authorized Browse. No media blobs.
CREATE TABLE catalog_index_state (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    sequence bigint NOT NULL DEFAULT 1
);
INSERT INTO catalog_index_state DEFAULT VALUES;
-- Retain deleted library ids until their stale projection is retired.
CREATE TABLE catalog_index_dirty (library_id uuid PRIMARY KEY, generation bigint NOT NULL);
INSERT INTO catalog_index_dirty SELECT id,1 FROM libraries;
CREATE TABLE catalog_index_watch_sequence (
    account_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    sequence bigint NOT NULL DEFAULT 0
);
INSERT INTO catalog_index_watch_sequence(account_id) SELECT id FROM users;
CREATE FUNCTION catalog_index_new_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN INSERT INTO catalog_index_watch_sequence(account_id) VALUES(NEW.id); RETURN NEW; END $$;
CREATE TRIGGER catalog_index_new_account AFTER INSERT ON users FOR EACH ROW EXECUTE FUNCTION catalog_index_new_account();
CREATE TABLE catalog_index_entries (
    kind text NOT NULL CHECK(kind IN ('movie','series')),
    media_id uuid NOT NULL,
    library_id uuid NOT NULL,
    title text NOT NULL,
    title_key text NOT NULL,
    overview text,
    discovered_at timestamptz,
    created_at timestamptz,
    release_date date,
    release_year integer,
    rating double precision,
    runtime bigint,
    popularity double precision,
    bitrate bigint,
    file_size bigint,
    content_rating text,
    resolution integer,
    genres text[] NOT NULL,
    watch_ids uuid[] NOT NULL,
    PRIMARY KEY(kind,media_id)
);
CREATE INDEX catalog_index_library ON catalog_index_entries(library_id,kind,media_id);
CREATE INDEX catalog_index_genres ON catalog_index_entries USING gin(genres);
CREATE INDEX catalog_index_title_search ON catalog_index_entries USING gin(title_key gin_trgm_ops);
CREATE INDEX catalog_index_overview_search ON catalog_index_entries USING gin(lower(overview) gin_trgm_ops);
CREATE INDEX catalog_index_title_key_asc ON catalog_index_entries(title_key ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_title_key_desc ON catalog_index_entries(title_key DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_discovered_at_asc ON catalog_index_entries(discovered_at ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_discovered_at_desc ON catalog_index_entries(discovered_at DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_created_at_asc ON catalog_index_entries(created_at ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_created_at_desc ON catalog_index_entries(created_at DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_release_date_asc ON catalog_index_entries(release_date ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_release_date_desc ON catalog_index_entries(release_date DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_rating_asc ON catalog_index_entries(rating ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_rating_desc ON catalog_index_entries(rating DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_runtime_asc ON catalog_index_entries(runtime ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_runtime_desc ON catalog_index_entries(runtime DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_popularity_asc ON catalog_index_entries(popularity ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_popularity_desc ON catalog_index_entries(popularity DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_bitrate_asc ON catalog_index_entries(bitrate ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_bitrate_desc ON catalog_index_entries(bitrate DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_file_size_asc ON catalog_index_entries(file_size ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_file_size_desc ON catalog_index_entries(file_size DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_content_rating_asc ON catalog_index_entries(content_rating ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_content_rating_desc ON catalog_index_entries(content_rating DESC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_resolution_asc ON catalog_index_entries(resolution ASC NULLS LAST,kind,media_id,library_id);
CREATE INDEX catalog_index_resolution_desc ON catalog_index_entries(resolution DESC NULLS LAST,kind,media_id,library_id);

CREATE FUNCTION catalog_index_date(value text) RETURNS date LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN RETURN value::date; EXCEPTION WHEN OTHERS THEN RETURN NULL; END $$;
CREATE FUNCTION catalog_index_number(value text) RETURNS double precision LANGUAGE sql IMMUTABLE AS $$
SELECT CASE WHEN value ~ '^-?[0-9]+([.][0-9]+)?$' AND length(value)<24 THEN value::double precision END $$;
CREATE VIEW catalog_index_source AS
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
    ARRAY[mr.id] watch_ids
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
    ) gs WHERE g IS NOT NULL ORDER BY lower(g)),facts.watch_ids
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

-- Transition tables invalidate once per nonempty source statement. Both old
-- and new owners are included for movement, availability changes and deletion.
CREATE FUNCTION catalog_index_invalidate() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE source text; ids uuid[]; revision bigint;
BEGIN
    source := CASE TG_OP WHEN 'INSERT' THEN 'SELECT * FROM new_rows' WHEN 'DELETE' THEN 'SELECT * FROM old_rows' ELSE 'SELECT * FROM old_rows UNION ALL SELECT * FROM new_rows' END;
    IF TG_ARGV[0]='library' THEN
        EXECUTE 'SELECT array_agg(DISTINCT library_id) FROM ('||source||') r' INTO ids;
    ELSIF TG_ARGV[0]='id' THEN
        EXECUTE 'SELECT array_agg(DISTINCT id) FROM ('||source||') r' INTO ids;
    ELSIF TG_ARGV[0]='series' THEN
        EXECUTE 'SELECT array_agg(DISTINCT s.library_id) FROM ('||source||') r JOIN series s ON s.id=r.series_id' INTO ids;
    ELSE
        EXECUTE 'SELECT array_agg(DISTINCT library_id) FROM (
            SELECT mr.library_id FROM ('||source||') r JOIN movie_references mr ON r.media_kind=''movie'' AND mr.id=r.media_id
            UNION SELECT s.library_id FROM ('||source||') r JOIN series s ON r.media_kind=''series'' AND s.id=r.media_id
            UNION SELECT s.library_id FROM ('||source||') r JOIN episode_references er ON r.media_kind=''episode'' AND er.id=r.media_id JOIN series s ON s.id=er.series_id
        ) owners' INTO ids;
    END IF;
    IF cardinality(ids)>0 THEN
        UPDATE catalog_index_state SET sequence=sequence+1 RETURNING sequence INTO revision;
        INSERT INTO catalog_index_dirty SELECT unnest(ids),revision
            ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation;
    END IF;
    RETURN NULL;
END $$;
CREATE FUNCTION catalog_index_invalidate_watch() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE source text;
BEGIN
    source := CASE TG_OP WHEN 'INSERT' THEN 'SELECT user_id FROM new_rows' WHEN 'DELETE' THEN 'SELECT user_id FROM old_rows' ELSE 'SELECT user_id FROM old_rows UNION SELECT user_id FROM new_rows' END;
    EXECUTE 'INSERT INTO catalog_index_watch_sequence(account_id,sequence)
        SELECT DISTINCT user_id,1 FROM ('||source||') r JOIN users u ON u.id=r.user_id ORDER BY user_id
        ON CONFLICT(account_id) DO UPDATE SET sequence=catalog_index_watch_sequence.sequence+1';
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_index_libraries_insert AFTER INSERT ON libraries REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('id');
CREATE TRIGGER catalog_index_libraries_update AFTER UPDATE ON libraries REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('id');
CREATE TRIGGER catalog_index_libraries_delete AFTER DELETE ON libraries REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('id');
CREATE TRIGGER catalog_index_movie_references_insert AFTER INSERT ON movie_references REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_references_update AFTER UPDATE ON movie_references REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_references_delete AFTER DELETE ON movie_references REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_media_files_insert AFTER INSERT ON media_files REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_media_files_update AFTER UPDATE ON media_files REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_media_files_delete AFTER DELETE ON media_files REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_metadata_insert AFTER INSERT ON movie_metadata REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_metadata_update AFTER UPDATE ON movie_metadata REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_metadata_delete AFTER DELETE ON movie_metadata REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_genres_insert AFTER INSERT ON movie_genres REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_genres_update AFTER UPDATE ON movie_genres REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_movie_genres_delete AFTER DELETE ON movie_genres REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_series_insert AFTER INSERT ON series REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_series_update AFTER UPDATE ON series REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_series_delete AFTER DELETE ON series REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('library');
CREATE TRIGGER catalog_index_episode_references_insert AFTER INSERT ON episode_references REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_episode_references_update AFTER UPDATE ON episode_references REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_episode_references_delete AFTER DELETE ON episode_references REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_metadata_insert AFTER INSERT ON series_metadata REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_metadata_update AFTER UPDATE ON series_metadata REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_metadata_delete AFTER DELETE ON series_metadata REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_genres_insert AFTER INSERT ON series_genres REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_genres_update AFTER UPDATE ON series_genres REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_series_genres_delete AFTER DELETE ON series_genres REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('series');
CREATE TRIGGER catalog_index_media_metadata_snapshots_insert AFTER INSERT ON media_metadata_snapshots REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('snapshot');
CREATE TRIGGER catalog_index_media_metadata_snapshots_update AFTER UPDATE ON media_metadata_snapshots REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('snapshot');
CREATE TRIGGER catalog_index_media_metadata_snapshots_delete AFTER DELETE ON media_metadata_snapshots REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate('snapshot');
CREATE TRIGGER catalog_index_user_watch_progress_insert AFTER INSERT ON user_watch_progress REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();
CREATE TRIGGER catalog_index_user_watch_progress_update AFTER UPDATE ON user_watch_progress REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();
CREATE TRIGGER catalog_index_user_watch_progress_delete AFTER DELETE ON user_watch_progress REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();
CREATE TRIGGER catalog_index_user_completed_media_insert AFTER INSERT ON user_completed_media REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();
CREATE TRIGGER catalog_index_user_completed_media_update AFTER UPDATE ON user_completed_media REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();
CREATE TRIGGER catalog_index_user_completed_media_delete AFTER DELETE ON user_completed_media REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_watch();

-- Caller owns a repeatable-read transaction. Shared lock permits concurrent
-- warm readers; changed snapshots fail with 40001 instead of stale publication.
CREATE FUNCTION catalog_index_prepare(scope uuid[]) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE revision bigint; dirty uuid[];
BEGIN
    IF EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=ANY(scope) OR NOT EXISTS(SELECT 1 FROM libraries l WHERE l.id=catalog_index_dirty.library_id)) THEN
        SELECT sequence INTO revision FROM catalog_index_state FOR UPDATE;
        SELECT array_agg(library_id) INTO dirty FROM catalog_index_dirty WHERE library_id=ANY(scope) OR NOT EXISTS(SELECT 1 FROM libraries l WHERE l.id=catalog_index_dirty.library_id);
        IF cardinality(dirty)>0 THEN
            DELETE FROM catalog_index_entries WHERE library_id=ANY(dirty);
            INSERT INTO catalog_index_entries SELECT * FROM catalog_index_source WHERE library_id=ANY(dirty);
            DELETE FROM catalog_index_dirty WHERE library_id=ANY(dirty);
        END IF;
    ELSE
        SELECT sequence INTO revision FROM catalog_index_state FOR SHARE;
    END IF;
    RETURN revision;
END $$;

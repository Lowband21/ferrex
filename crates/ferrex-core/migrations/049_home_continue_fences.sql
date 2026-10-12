-- Fence the additional native Home Continue inputs.
-- Additive to001-048; no projection storage or rebuild changes.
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
        fields := 'r.id,r.series_id,r.library_id,r.season_number,r.tmdb_series_id';
        owners := 'SELECT library_id,''series''::text kind,series_id media_id FROM changed';
    WHEN 'media_files' THEN
        fields := 'r.id,r.library_id,r.media_id,r.media_type,r.is_available,r.tombstoned_at,r.discovered_at,r.created_at,r.file_size,
            catalog_index_number(r.technical_metadata->>''height'')::integer height,
            catalog_index_number(r.technical_metadata->>''bitrate'')::bigint bitrate';
        owners := 'SELECT library_id,''movie''::text kind,media_id FROM changed WHERE media_type=''movie''
            UNION SELECT mr.library_id,''movie'',mr.id FROM changed f JOIN movie_references mr ON mr.file_id=f.id
            UNION SELECT s.library_id,''series'',s.id FROM changed f JOIN episode_references er ON er.file_id=f.id JOIN series s ON s.id=er.series_id';
    WHEN 'episode_references' THEN
        fields := 'r.id,r.series_id,r.file_id,r.season_id,r.season_number,r.episode_number,r.tmdb_series_id,r.discovered_at';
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
        INSERT INTO catalog_index_dirty(library_id,source_revision)
        SELECT DISTINCT o.library_id,r.sequence FROM owners o CROSS JOIN revision r ORDER BY o.library_id
        ON CONFLICT(library_id) DO UPDATE SET source_revision=EXCLUDED.source_revision';
    RETURN NULL;
END $$;

-- Home Continue reads episode identity state, not only generic progress rows.
-- Preserve factual no-ops and ignore last_media_uuid, which is not authority.
CREATE FUNCTION catalog_index_invalidate_episode_watch() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE fields text := 'r.user_id,r.tmdb_series_id,r.season_number,r.episode_number,r.position,r.duration,r.last_watched,r.is_completed'; source text;
BEGIN
    source := CASE TG_OP
        WHEN 'INSERT' THEN 'SELECT '||fields||' FROM new_rows r'
        WHEN 'DELETE' THEN 'SELECT '||fields||' FROM old_rows r'
        ELSE 'WITH old_projected AS MATERIALIZED(SELECT '||fields||' FROM old_rows r),
                   new_projected AS MATERIALIZED(SELECT '||fields||' FROM new_rows r)
              (SELECT * FROM old_projected EXCEPT SELECT * FROM new_projected)
              UNION (SELECT * FROM new_projected EXCEPT SELECT * FROM old_projected)'
    END;
    EXECUTE 'INSERT INTO catalog_index_watch_sequence(account_id,sequence)
        SELECT DISTINCT user_id,1 FROM ('||source||') r JOIN users u ON u.id=r.user_id ORDER BY user_id
        ON CONFLICT(account_id) DO UPDATE SET sequence=catalog_index_watch_sequence.sequence+1';
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_index_episode_watch_insert AFTER INSERT ON user_episode_state REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_episode_watch();
CREATE TRIGGER catalog_index_episode_watch_update AFTER UPDATE ON user_episode_state REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_episode_watch();
CREATE TRIGGER catalog_index_episode_watch_delete AFTER DELETE ON user_episode_state REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION catalog_index_invalidate_episode_watch();

-- Retire stamps issued before the additional Home inputs were fenced.
UPDATE catalog_index_state SET sequence=sequence+1;
UPDATE catalog_index_watch_sequence SET sequence=sequence+1;

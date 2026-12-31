-- The recorder publishes ordinary local references. Its roots have no scanner
-- paths. Credentials, upstream endpoints and transient buffers stay out of
-- this schema. The schedule and catalogue change in the same transaction.
SET LOCAL search_path = ferrex, public;

CREATE TABLE ferrex.broadcast_state (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL CHECK (revision > 0),
    ledger jsonb NOT NULL CHECK (jsonb_typeof(ledger)='object')
);

-- Coordinate with the catalogue's canonical root check (migration 077).
-- A registered recording volume stays private even with TV disabled. Starting
-- a scan on a parent could otherwise import a private or unfinished broadcast.
CREATE TABLE ferrex.broadcast_storage (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    folder text NOT NULL CHECK (folder LIKE '/%')
);

CREATE FUNCTION ferrex.broadcast_overlap(a text,b text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT starts_with(rtrim(a,'/')||'/',rtrim(b,'/')||'/')
        OR starts_with(rtrim(b,'/')||'/',rtrim(a,'/')||'/')
$$;

CREATE FUNCTION ferrex.broadcast_guard_storage() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND NEW.paths IS NOT DISTINCT FROM OLD.paths THEN RETURN NEW; END IF;
    IF cardinality(NEW.paths)=0 THEN RETURN NEW; END IF;
    PERFORM pg_advisory_xact_lock(1178947672,77);
    IF EXISTS (
        SELECT FROM ferrex.broadcast_storage b CROSS JOIN unnest(NEW.paths) p
        WHERE ferrex.broadcast_overlap(b.folder,p)
    ) THEN
        RAISE EXCEPTION 'Choose a library folder outside recording storage'
            USING ERRCODE='23514', CONSTRAINT='catalog_library_roots';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER broadcast_guard_storage BEFORE INSERT OR UPDATE OF paths ON ferrex.libraries
    FOR EACH ROW EXECUTE FUNCTION ferrex.broadcast_guard_storage();

CREATE TABLE ferrex.broadcast_roots (
    library_id uuid PRIMARY KEY REFERENCES ferrex.libraries(id) ON DELETE RESTRICT,
    origin uuid NOT NULL,
    episodic boolean NOT NULL,
    everyone boolean NOT NULL,
    audience uuid[] NOT NULL,
    UNIQUE (origin,episodic)
);

-- Recovery retains each managed library's identity. Access comes from the
-- active configuration, so audience changes need no recovery file rewrite.
CREATE TRIGGER kept_recording_identity AFTER INSERT OR DELETE OR TRUNCATE
    OR UPDATE OF library_id,origin,episodic ON ferrex.broadcast_roots
    FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

-- The same snapshot carries the opt-in lookup settings from 135 and 145.
CREATE TRIGGER kept_library_lookup AFTER UPDATE OF anime_lookup,music_lookup ON ferrex.libraries
    FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

CREATE TABLE ferrex.broadcast_assets (
    recording uuid PRIMARY KEY,
    file_id uuid NOT NULL UNIQUE REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    home uuid NOT NULL REFERENCES ferrex.broadcast_roots(library_id),
    station text NOT NULL,
    recorded_at timestamptz NOT NULL,
    permanent boolean NOT NULL DEFAULT false,
    trashed boolean NOT NULL DEFAULT false,
    CHECK (NOT (permanent AND trashed))
);

-- A grant to all libraries never bypasses a source restriction. Keep the
-- original private-root and account-policy checks for every library.
CREATE OR REPLACE FUNCTION ferrex.content_account_can_read_library(p_account uuid, p_library uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM ferrex.account_content_policies p
        JOIN ferrex.users u ON u.id=p.account_id AND u.is_active
        JOIN ferrex.libraries l ON l.id=p_library
        LEFT JOIN ferrex.broadcast_roots b ON b.library_id=l.id
        WHERE p.account_id=p_account
          AND (p.all_libraries OR EXISTS (
              SELECT 1 FROM ferrex.account_library_grants g
              WHERE g.account_id=p_account AND g.library_id=p_library
          ))
          AND (l.private_owner_id IS NULL OR l.private_owner_id=p_account OR EXISTS (
              SELECT 1 FROM ferrex.private_library_members m
              WHERE m.account_id=p_account AND m.library_id=p_library
          ))
          AND (b.library_id IS NULL OR b.everyone OR p_account=ANY(b.audience))
    )
$$;

-- Changes to the explicit source audience invalidate cached corpus snapshots.
CREATE TRIGGER broadcast_audience_changed AFTER INSERT OR UPDATE OR DELETE
    ON ferrex.broadcast_roots FOR EACH ROW
    EXECUTE FUNCTION ferrex.advance_content_corpus_revision();

CREATE FUNCTION ferrex.broadcast_configure(config jsonb) RETURNS boolean
LANGUAGE plpgsql SET search_path=ferrex,public AS $$
DECLARE
    roots jsonb := config->'libraries';
    private_folder text := config->>'folder';
    r record;
    display text;
    suffix int;
BEGIN
    PERFORM pg_advisory_xact_lock(1178947672,77);
    PERFORM 1 FROM content_access_server FOR UPDATE;
    IF private_folder IS NOT NULL THEN
        IF EXISTS (SELECT FROM libraries l CROSS JOIN unnest(l.paths) p WHERE broadcast_overlap(private_folder,p)) THEN
            RAISE EXCEPTION 'Recording storage overlaps a library' USING ERRCODE='23514';
        END IF;
        IF EXISTS (SELECT FROM broadcast_storage WHERE folder<>private_folder)
           AND EXISTS (SELECT FROM broadcast_assets) THEN
            RAISE EXCEPTION 'Keep the existing recording mount point' USING ERRCODE='23514';
        END IF;
        INSERT INTO broadcast_storage(folder) VALUES(private_folder)
          ON CONFLICT(singleton) DO UPDATE SET folder=excluded.folder WHERE broadcast_storage.folder<>excluded.folder;
    END IF;
    PERFORM set_config('ferrex.recording_write','on',true);
    FOR r IN SELECT * FROM jsonb_to_recordset(roots) AS spec(
        library uuid, origin uuid, name text, episodic boolean, everyone boolean, audience uuid[]
    ) LOOP
        display := r.name;
        suffix := 1;
        WHILE EXISTS (SELECT FROM libraries WHERE lower(name)=lower(display) AND id<>r.library) LOOP
            suffix := suffix+1;
            display := r.name || ' (' || suffix || ')';
        END LOOP;
        IF NOT EXISTS (SELECT 1 FROM broadcast_roots WHERE library_id=r.library) THEN
            -- Fail on any ordinary library collision. An id or a name never
            -- gives authority to turn an existing library into DVR storage.
            INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes)
                VALUES(r.library,display,CASE WHEN r.episodic THEN 'tvshows' ELSE 'movies' END,
                    ARRAY[]::text[],false,false);
            INSERT INTO broadcast_roots VALUES(r.library,r.origin,r.episodic,r.everyone,r.audience);
        ELSE
            UPDATE libraries SET name=display WHERE id=r.library AND name<>display;
            UPDATE broadcast_roots SET everyone=r.everyone,audience=r.audience
             WHERE library_id=r.library AND origin=r.origin AND episodic=r.episodic
               AND (everyone,audience) IS DISTINCT FROM (r.everyone,r.audience);
        END IF;
    END LOOP;
    UPDATE broadcast_roots b SET everyone=false,audience='{}'
      WHERE (everyone OR cardinality(audience)>0)
        AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(roots) AS elt(value) WHERE (elt.value->>'library')::uuid=b.library_id);
    RETURN true;
END $$;

CREATE FUNCTION ferrex.broadcast_guard_library() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM ferrex.broadcast_roots WHERE library_id=OLD.id)
       AND ((NEW.name IS DISTINCT FROM OLD.name AND current_setting('ferrex.recording_write',true) IS DISTINCT FROM 'on')
            OR NEW.paths IS DISTINCT FROM OLD.paths OR NEW.auto_scan OR NEW.watch_for_changes
            OR NEW.anime_profile OR NOT NEW.enabled) THEN
        RAISE EXCEPTION 'Recording libraries are managed by Live TV' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER broadcast_guard_library BEFORE UPDATE ON ferrex.libraries
    FOR EACH ROW EXECUTE FUNCTION ferrex.broadcast_guard_library();

-- A regular library scan cannot tombstone a retained file whose address is
-- deliberately outside the scanned collection, or revive a trashed one.
CREATE FUNCTION ferrex.broadcast_guard_asset() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        -- A match correction may forget a file so the scanner finds it
        -- again. Recordings lie outside scanned roots. Only expiration (which
        -- removes the asset first) or removing the entire destination library
        -- can forget one. Neither action grants permission to unlink a file.
        IF EXISTS (SELECT FROM ferrex.broadcast_assets a WHERE a.file_id=OLD.id
                   AND (NOT a.permanent OR EXISTS (SELECT FROM ferrex.libraries l WHERE l.id=OLD.library_id))) THEN
            RAISE EXCEPTION 'Manage this recording in Live TV' USING ERRCODE='23514';
        END IF;
        RETURN OLD;
    END IF;
    IF EXISTS (SELECT 1 FROM ferrex.broadcast_assets WHERE file_id=OLD.id)
       AND current_setting('ferrex.recording_write',true) IS DISTINCT FROM 'on' THEN
        -- A probe may replace the technical metadata wholesale. Keep the
        -- immutable provenance used by the private federation export filter.
        IF OLD.technical_metadata->'broadcast' IS NOT NULL THEN
            IF jsonb_typeof(NEW.technical_metadata)='object' THEN
                NEW.technical_metadata := jsonb_set(NEW.technical_metadata,'{broadcast}',OLD.technical_metadata->'broadcast');
            ELSE
                NEW.technical_metadata := OLD.technical_metadata;
            END IF;
        END IF;
        IF (OLD.library_id,OLD.media_id,OLD.file_path,OLD.media_type)
           IS DISTINCT FROM (NEW.library_id,NEW.media_id,NEW.file_path,NEW.media_type) THEN
            RAISE EXCEPTION 'Recording address is managed by Live TV' USING ERRCODE='23514';
        END IF;
        IF (OLD.is_available,OLD.tombstoned_at) IS DISTINCT FROM (NEW.is_available,NEW.tombstoned_at)
            THEN RETURN NULL; END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER broadcast_guard_asset BEFORE UPDATE OF library_id,media_id,file_path,media_type,
    is_available,tombstoned_at,technical_metadata ON ferrex.media_files FOR EACH ROW
    EXECUTE FUNCTION ferrex.broadcast_guard_asset();

CREATE TRIGGER broadcast_guard_removal BEFORE DELETE ON ferrex.media_files
    FOR EACH ROW WHEN (OLD.technical_metadata ? 'broadcast')
    EXECUTE FUNCTION ferrex.broadcast_guard_asset();

-- Check actual accounts at the point of filing, including those currently
-- disabled. A destination cannot acquire an audience by moving an edition.
CREATE FUNCTION ferrex.broadcast_can_file(actor uuid, original uuid, destination uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM ferrex.libraries dst
        JOIN ferrex.libraries src ON src.id=original AND src.library_type=dst.library_type
        JOIN ferrex.broadcast_roots b ON b.library_id=src.id
        WHERE dst.id=destination AND dst.enabled AND dst.private_owner_id IS NULL
          AND cardinality(dst.paths)>0
          AND NOT EXISTS (SELECT FROM ferrex.broadcast_roots WHERE library_id=dst.id)
          AND ferrex.content_account_can_read_library(actor,original)
          AND ferrex.content_account_can_read_library(actor,destination)
          AND NOT EXISTS (
              SELECT FROM ferrex.account_content_policies p
              WHERE (p.all_libraries OR EXISTS (SELECT FROM ferrex.account_library_grants g
                     WHERE g.account_id=p.account_id AND g.library_id=destination))
                AND (NOT (b.everyone OR p.account_id=ANY(b.audience))
                     OR NOT (p.all_libraries OR EXISTS (SELECT FROM ferrex.account_library_grants g
                           WHERE g.account_id=p.account_id AND g.library_id=original)))
          )
    )
$$;

CREATE FUNCTION ferrex.broadcast_destinations(actor uuid) RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT COALESCE(jsonb_agg(row_to_json(allowed) ORDER BY allowed.name,allowed.id),'[]'::jsonb)
    FROM (
        SELECT l.id,l.name,b.episodic AS series,array_agg(b.origin ORDER BY b.origin) AS sources
        FROM ferrex.libraries l CROSS JOIN ferrex.broadcast_roots b
        WHERE ferrex.broadcast_can_file(actor,b.library_id,l.id)
        GROUP BY l.id,l.name,b.episodic
    ) allowed
$$;

-- Counts reflect playable episodes immediately. Trash keeps the references
-- until expiry, so counting the references alone would include hidden rows.
CREATE FUNCTION ferrex.broadcast_recount(show_uuid uuid, season_uuid uuid)
RETURNS void LANGUAGE plpgsql SET search_path=ferrex,public AS $$
BEGIN
    UPDATE series_metadata SET (number_of_seasons,number_of_episodes)=(
        SELECT count(DISTINCT e.season_id),count(*)
        FROM episode_references e JOIN media_files f ON f.id=e.file_id
        WHERE e.series_id=show_uuid AND f.is_available AND f.tombstoned_at IS NULL
    ) WHERE series_id=show_uuid;
    UPDATE season_metadata SET episode_count=(
        SELECT count(*) FROM episode_references e JOIN media_files f ON f.id=e.file_id
        WHERE e.season_id=season_uuid AND f.is_available AND f.tombstoned_at IS NULL
    ) WHERE season_id=season_uuid;
END $$;

-- A recording is always a separate local edition. The caller supplies
-- source- and library-qualified parent IDs. An occupied episode number
-- gets a distinct edition instead of replacing any existing file.
CREATE FUNCTION ferrex.broadcast_publish(doc jsonb) RETURNS jsonb
LANGUAGE plpgsql SET search_path=ferrex,public AS $$
DECLARE
    item uuid := (doc->>'item')::uuid;
    fid uuid := (doc->>'file')::uuid;
    original uuid := (doc->>'home')::uuid;
    actor uuid := (doc->>'owner')::uuid;
    dst uuid := (doc->>'library')::uuid;
    episodic boolean := (doc->>'series') IS NOT NULL;
    show_id uuid := (doc->>'series')::uuid;
    season_id_new uuid := (doc->>'season')::uuid;
    sn smallint := (doc->>'season_number')::smallint;
    en smallint := (doc->>'episode_number')::smallint;
    station_name text := doc->>'station';
    aired timestamptz := to_timestamp((doc->>'aired')::bigint);
    programme text := doc->>'title';
    original_date date := (doc->>'original_date')::date;
    edition_title text := programme || ' · Recorded ' || to_char(aired AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI UTC');
    blurb text := concat_ws(E'\n',station_name || ' · Recorded ' || to_char(aired AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI UTC'),doc->>'description');
    runtime_minutes int := greatest(1,((doc->>'duration_ms')::bigint+59999)/60000);
    existing broadcast_assets%ROWTYPE;
    prior_episode episode_references%ROWTYPE;
    old_key text;
    new_key text;
    batch bigint;
    moving boolean;
    moved_file uuid;
BEGIN
    -- Source access and catalogue projection have their own write fences.
    PERFORM 1 FROM content_access_server FOR UPDATE;
    PERFORM sequence FROM catalog_index_state FOR UPDATE;
    IF original<>dst THEN
        -- An account edit can replace the whole grant list or create a
        -- new all-libraries account without changing the corpus revision.
        -- Keep this audience stable through commit. On a concurrent edit,
        -- decline filing so the recorder can publish in its original home.
        BEGIN
            LOCK TABLE account_content_policies, account_library_grants IN SHARE MODE NOWAIT;
        EXCEPTION WHEN lock_not_available THEN
            RETURN NULL;
        END;
    END IF;
    -- Allow FOR KEY SHARE readers validating a library id for a grant.
    PERFORM 1 FROM libraries WHERE id IN (original,dst) ORDER BY id FOR NO KEY UPDATE;
    IF NOT EXISTS (SELECT 1 FROM broadcast_roots b WHERE b.library_id=original
                   AND b.episodic=(show_id IS NOT NULL) AND b.origin=(doc->>'origin')::uuid)
       OR NOT content_account_can_read_library(actor,original)
       OR (original<>dst AND NOT broadcast_can_file(actor,original,dst))
       THEN RETURN NULL; END IF;
    SELECT * INTO existing FROM broadcast_assets WHERE recording=item FOR UPDATE;
    moving := FOUND;
    IF moving AND (existing.permanent OR existing.trashed OR existing.home<>original
               OR existing.file_id<>fid OR dst=original)
        THEN RETURN NULL; END IF;
    PERFORM set_config('ferrex.recording_write','on',true);
    IF moving THEN
        -- Each indexed cue includes the library as part of the file and
        -- transcript keys. Move all of them in one statement so the
        -- composite foreign keys are valid at the end of the statement.
        WITH moved AS (
            UPDATE media_files SET library_id=dst,updated_at=now()
            WHERE id=fid AND media_id=item AND library_id=original AND is_available AND tombstoned_at IS NULL
            RETURNING id
        ), status AS (
            UPDATE transcript_processing_status SET library_id=dst WHERE media_file_id IN (SELECT id FROM moved)
        ), sources AS (
            UPDATE transcript_sources SET library_id=dst WHERE media_file_id IN (SELECT id FROM moved)
        ), cues AS (
            UPDATE transcript_segments SET library_id=dst WHERE media_file_id IN (SELECT id FROM moved)
        )
        SELECT id INTO moved_file FROM moved;
        IF moved_file IS DISTINCT FROM fid THEN RAISE EXCEPTION 'Recording file changed'; END IF;
        UPDATE broadcast_assets SET permanent=true WHERE recording=item;
    ELSE
        INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata,created_at)
            VALUES(fid,dst,item,CASE WHEN episodic THEN 'episode'::media_type ELSE 'movie'::media_type END,
                doc->>'path',doc->>'filename',(doc->>'bytes')::bigint,doc->'technical',aired);
        INSERT INTO broadcast_assets(recording,file_id,home,station,recorded_at,permanent)
            VALUES(item,fid,original,station_name,aired,dst<>original);
    END IF;
    IF NOT episodic THEN
        IF moving THEN
            -- The target has its own batch allocator. Only the local
            -- reference created for this exact recording may be re-batched.
            DELETE FROM movie_references WHERE id=item AND library_id=original AND file_id=fid
                AND tmdb_id IS NULL AND local_watch_id=local_subject(item);
            IF NOT FOUND THEN RAISE EXCEPTION 'Recording identity changed'; END IF;
        END IF;
        INSERT INTO movie_references(id,library_id,file_id,title,local_watch_id,created_at)
            VALUES(item,dst,fid,edition_title,local_subject(item),aired)
            RETURNING batch_id INTO batch;
        INSERT INTO movie_metadata(movie_id,library_id,batch_id,title,original_title,overview,release_date,runtime)
            VALUES(item,dst,batch,edition_title,
                programme,blurb,CASE WHEN doc#>>'{technical,broadcast,genre}'='film' THEN original_date
                    ELSE coalesce(original_date,(aired AT TIME ZONE 'UTC')::date) END,runtime_minutes);
        INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name)
            SELECT item,dst,batch,g.id,g.name FROM jsonb_to_recordset(doc->'genres') AS g(id bigint,name text)
            ON CONFLICT(movie_id,genre_id) DO NOTHING;
    ELSE
        IF EXISTS (SELECT 1 FROM episode_references e WHERE e.series_id=show_id
                    AND e.season_number=sn AND e.episode_number=en AND e.id<>item) THEN
            show_id := (doc->>'edition_series')::uuid;
            season_id_new := (doc->>'edition_season')::uuid;
        END IF;
        INSERT INTO series(id,library_id,title,local_watch_id,created_at)
            VALUES(show_id,dst,programme || ' · Recordings',local_subject(show_id),aired)
            ON CONFLICT(id) DO NOTHING;
        IF NOT EXISTS (SELECT 1 FROM series s WHERE s.id=show_id AND s.library_id=dst
                       AND s.tmdb_id IS NULL AND s.local_watch_id=local_subject(show_id))
            THEN RAISE EXCEPTION 'Series identity collision'; END IF;
        INSERT INTO series_metadata(series_id,name,original_name,overview)
            VALUES(show_id,programme || ' · Recordings',programme,station_name)
            ON CONFLICT(series_id) DO NOTHING;
        INSERT INTO series_genres(series_id,genre_id,name)
            SELECT show_id,g.id,g.name FROM jsonb_to_recordset(doc->'genres') AS g(id bigint,name text)
            ON CONFLICT(series_id,genre_id) DO NOTHING;
        INSERT INTO season_references(id,series_id,season_number,library_id,created_at)
            VALUES(season_id_new,show_id,sn,dst,aired) ON CONFLICT(id) DO NOTHING;
        IF NOT EXISTS (SELECT 1 FROM season_references se WHERE se.id=season_id_new
            AND se.series_id=show_id AND se.library_id=dst AND se.season_number=sn AND se.tmdb_series_id IS NULL)
            THEN RAISE EXCEPTION 'Season identity collision'; END IF;
        INSERT INTO season_metadata(season_id,name) VALUES(season_id_new,'Season '||sn)
            ON CONFLICT(season_id) DO NOTHING;
        IF moving THEN
            SELECT e.* INTO STRICT prior_episode FROM episode_references e
                JOIN series s ON s.id=e.series_id AND s.library_id=original
                WHERE e.id=item AND e.file_id=fid AND e.tmdb_series_id IS NULL FOR UPDATE OF e;
            SELECT episode_watch_key(NULL,s.local_watch_id,prior_episode.season_number,prior_episode.episode_number)
                INTO STRICT old_key FROM series s WHERE s.id=prior_episode.series_id;
            new_key := episode_watch_key(NULL,local_subject(show_id),sn,en);
            -- Position and completion use the unchanged UUID. Move the
            -- series-qualified ledger keys in this same transaction too.
            IF old_key IS DISTINCT FROM new_key THEN
                UPDATE watch_viewings SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
                UPDATE channel_item_progress SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
                UPDATE watch_ordinary_mutations SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
                UPDATE watch_events SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
                UPDATE user_global_watch_state SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
                UPDATE channel_activity_facts SET canonical_media_key=new_key WHERE canonical_media_key=old_key;
            END IF;
            UPDATE episode_references SET series_id=show_id,season_id=season_id_new WHERE id=item;
            DELETE FROM season_references se WHERE se.id=prior_episode.season_id
                AND NOT EXISTS (SELECT FROM episode_references e WHERE e.season_id=se.id);
            DELETE FROM series s WHERE s.id=prior_episode.series_id
                AND NOT EXISTS (SELECT FROM episode_references e WHERE e.series_id=s.id);
        ELSE
            INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,created_at)
                VALUES(item,show_id,season_id_new,fid,sn,en,aired);
            INSERT INTO episode_metadata(episode_id,season_number,episode_number,name,overview,air_date,runtime)
                VALUES(item,sn,en,coalesce(doc->>'subtitle',programme || ' · ' || to_char(aired AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI')),
                    blurb,coalesce(original_date,(aired AT TIME ZONE 'UTC')::date),runtime_minutes);
            INSERT INTO episode_file_memberships(file_id,episode_id,position,source)
                VALUES(fid,item,0,jsonb_build_object('recording',item,'station',station_name));
        END IF;
        PERFORM broadcast_recount(show_id,season_id_new);
        IF moving THEN
            PERFORM broadcast_recount(prior_episode.series_id,prior_episode.season_id);
        END IF;
    END IF;
    IF moving THEN
        -- Keep an audit entry's original label and timestamps. Only this
        -- episode moves, even if its siblings stay in the old library.
        UPDATE playback_history SET library_id=dst,title_id=coalesce(show_id,item)
            WHERE media_file_id=fid AND library_id=original;
    END IF;
    RETURN jsonb_build_object('item',item,'file',fid,'library',dst,'series',show_id,'season',season_id_new);
END $$;

-- Retention cannot act on a permanent file, even if a stale job or a
-- restored backup incorrectly believes it is an ordinary recording.
CREATE FUNCTION ferrex.broadcast_trash(item uuid, hide boolean) RETURNS boolean
LANGUAGE plpgsql SET search_path=ferrex,public AS $$
DECLARE
    fid uuid;
BEGIN
    PERFORM sequence FROM catalog_index_state FOR UPDATE;
    PERFORM set_config('ferrex.recording_write','on',true);
    UPDATE broadcast_assets SET trashed=hide
     WHERE recording=item AND NOT permanent AND trashed<>hide RETURNING file_id INTO fid;
    IF NOT FOUND THEN RETURN false; END IF;
    UPDATE media_files SET is_available=NOT hide,
        tombstoned_at=CASE WHEN hide THEN now() END,
        tombstone_reason=CASE WHEN hide THEN 'Recording in trash' END
     WHERE id=fid AND media_id=item AND library_id=(SELECT home FROM broadcast_assets WHERE recording=item);
    IF NOT FOUND THEN RAISE EXCEPTION 'Recording no longer managed'; END IF;
    PERFORM broadcast_recount(e.series_id,e.season_id) FROM episode_references e WHERE e.id=item;
    RETURN true;
END $$;

CREATE FUNCTION ferrex.broadcast_expire(item uuid) RETURNS boolean
LANGUAGE plpgsql SET search_path=ferrex,public AS $$
DECLARE
    fid uuid;
    prior episode_references%ROWTYPE;
BEGIN
    PERFORM sequence FROM catalog_index_state FOR UPDATE;
    SELECT a.file_id INTO fid FROM broadcast_assets a JOIN media_files f ON f.id=a.file_id
     WHERE a.recording=item AND a.trashed AND NOT a.permanent AND a.home=f.library_id
       AND f.media_id=item AND NOT f.is_available FOR UPDATE OF a,f;
    IF NOT FOUND THEN RETURN false; END IF;
    SELECT * INTO prior FROM episode_references WHERE id=item AND file_id=fid;
    DELETE FROM broadcast_assets WHERE recording=item AND file_id=fid;
    DELETE FROM media_files WHERE id=fid;
    DELETE FROM season_references se WHERE se.id=prior.season_id
        AND NOT EXISTS (SELECT FROM episode_references e WHERE e.season_id=se.id);
    DELETE FROM series s WHERE s.id=prior.series_id
        AND NOT EXISTS (SELECT FROM episode_references e WHERE e.series_id=s.id);
    RETURN true;
END $$;

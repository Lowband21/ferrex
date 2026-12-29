-- A regular video has a physical timeline. Its markers do not live on the
-- logical movie, the episode identity or the library-wide metadata response.
SET LOCAL search_path = ferrex, public;

CREATE TABLE ferrex.playback_marker_settings (
    library_id uuid PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE,
    policy jsonb NOT NULL CHECK (jsonb_typeof(policy)='object')
);

CREATE TABLE ferrex.playback_markers (
    file_id uuid PRIMARY KEY REFERENCES media_files(id) ON DELETE CASCADE,
    media_id uuid NOT NULL,
    source_stamp text NOT NULL,
    revision uuid NOT NULL DEFAULT gen_random_uuid(),
    source_revision uuid NOT NULL,
    duration_ms bigint NOT NULL CHECK (duration_ms > 0),
    -- Only local rule replay reads labels. The playback query reads the
    -- compact typed answer and never sees labels or analysis payloads.
    chapters jsonb,
    recognized jsonb NOT NULL DEFAULT '[]',
    sidecar jsonb,
    -- Never silently rebind the previous cut's sidecar to a replacement.
    sidecar_pending boolean NOT NULL DEFAULT false,
    suggestions jsonb NOT NULL DEFAULT '[]',
    -- At most three distinct issues per offered jump. Keep only what a
    -- reviewer needs to reproduce the problem. No viewer or session id.
    reports jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_array_length(reports)<=192),
    edited jsonb,
    edit_stamp text,
    previous_edit jsonb,
    published jsonb NOT NULL DEFAULT '{}',
    stale boolean NOT NULL DEFAULT false,
    analyzed boolean NOT NULL DEFAULT false,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (chapters IS NULL OR jsonb_array_length(chapters) <= 512),
    CHECK (jsonb_array_length(recognized) <= 64),
    CHECK (jsonb_array_length(suggestions) <= 64)
);

-- A playback keeps the source it opened. A later replacement can reuse
-- a file id and duration without granting old decoders its new cues.
ALTER TABLE ferrex.playbacks ADD COLUMN marker_source_revision uuid;

-- Background suggestions and manual edits rotate the map revision. A
-- delivery keeps its original end decision while the presentation itself
-- stays current. Replacing the file must fence both kinds of revision.
CREATE FUNCTION ferrex.bind_marker_source() RETURNS trigger
LANGUAGE plpgsql SET search_path = ferrex, pg_catalog AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        NEW.source_revision := NEW.revision;
    ELSIF (NEW.source_stamp,NEW.media_id,NEW.duration_ms)
        IS DISTINCT FROM (OLD.source_stamp,OLD.media_id,OLD.duration_ms) THEN
        NEW.source_revision := gen_random_uuid();
        NEW.reports := '[]';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER bind_marker_source
BEFORE INSERT OR UPDATE OF source_stamp,media_id,duration_ms ON playback_markers
FOR EACH ROW EXECUTE FUNCTION ferrex.bind_marker_source();

-- The scanner may finish probing before a movie or episode has an id. Keep
-- short-lived evidence under the same file observation as the eventual job.
CREATE TABLE ferrex.playback_marker_imports (
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    stamp text NOT NULL,
    chapters jsonb NOT NULL CHECK (jsonb_array_length(chapters) <= 512),
    duration_ms bigint NOT NULL CHECK (duration_ms > 0),
    observed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (library_id, stamp)
);
CREATE INDEX playback_marker_imports_age ON playback_marker_imports (observed_at);

-- A feature is disposable. Eviction cannot erase a published decision or
-- a pinned/suppressed list. One byte budget per library, both ends together.
CREATE TABLE ferrex.playback_marker_features (
    file_id uuid PRIMARY KEY REFERENCES playback_markers(file_id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    series_id uuid NOT NULL,
    season smallint NOT NULL,
    episode smallint NOT NULL,
    source_stamp text NOT NULL,
    opening bytea,
    ending bytea,
    used_at timestamptz NOT NULL DEFAULT now(),
    CHECK (octet_length(opening) <= 2097152 AND octet_length(ending) <= 2097152)
);
CREATE INDEX playback_marker_peers ON playback_marker_features
    (library_id, series_id, season, episode);
CREATE INDEX playback_marker_eviction ON playback_marker_features (library_id, used_at);

-- Maintain one counter rather than summing the entire cache on every
-- episode. Cascading deletes also release space. It is disposable state.
CREATE TABLE ferrex.playback_marker_storage (
    library_id uuid PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE,
    bytes bigint NOT NULL CHECK (bytes>=0)
);
CREATE FUNCTION ferrex.marker_feature_bytes() RETURNS trigger
LANGUAGE plpgsql SET search_path = ferrex, pg_catalog AS $$
DECLARE
    old_size bigint = coalesce(octet_length(OLD.opening),0) + coalesce(octet_length(OLD.ending),0);
    new_size bigint = coalesce(octet_length(NEW.opening),0) + coalesce(octet_length(NEW.ending),0);
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE playback_marker_storage SET bytes=bytes-old_size WHERE library_id=OLD.library_id;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        INSERT INTO playback_marker_storage AS s(library_id,bytes)
            VALUES (NEW.library_id,new_size)
            ON CONFLICT (library_id) DO UPDATE SET bytes=s.bytes+excluded.bytes;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER marker_feature_space
AFTER INSERT OR UPDATE OF opening,ending,library_id OR DELETE ON playback_marker_features
FOR EACH ROW EXECUTE FUNCTION ferrex.marker_feature_bytes();

CREATE FUNCTION ferrex.trim_marker_cache(library uuid,budget bigint) RETURNS void
LANGUAGE plpgsql SET search_path = ferrex,pg_catalog AS $$
DECLARE
    excess bigint;
    victim record;
BEGIN
    SELECT bytes-budget INTO excess FROM playback_marker_storage
       WHERE library_id=library FOR UPDATE;
    IF excess IS NULL OR excess<=0 THEN RETURN; END IF;
    FOR victim IN SELECT file_id, coalesce(octet_length(opening),0)
                       + coalesce(octet_length(ending),0) AS size
              FROM playback_marker_features WHERE library_id=library
              ORDER BY used_at, file_id FOR UPDATE
    LOOP
        DELETE FROM playback_marker_features WHERE file_id=victim.file_id;
        excess := excess-victim.size;
        EXIT WHEN excess<=0;
    END LOOP;
END
$$;

-- A reviewed theme can outlive the original episode. Its replaceable
-- signature is a cut-local example. Absolute sample times are never copied.
CREATE TABLE ferrex.playback_marker_themes (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    series_id uuid NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    season smallint NOT NULL,
    original uuid REFERENCES media_files(id) ON DELETE SET NULL,
    start_ms bigint NOT NULL,
    end_ms bigint NOT NULL,
    signature bytea NOT NULL CHECK (octet_length(signature) <= 2097152),
    CHECK (start_ms >= 0 AND end_ms > start_ms),
    UNIQUE (original)
);
CREATE INDEX playback_marker_theme_series ON playback_marker_themes
    (library_id, series_id, season);

-- Coalescing, recoverable background work. Rotating a token retires an
-- in-flight result without holding any connection during decoding.
CREATE TABLE ferrex.playback_marker_jobs (
    file_id uuid PRIMARY KEY REFERENCES media_files(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    token uuid NOT NULL DEFAULT gen_random_uuid(),
    kind text NOT NULL DEFAULT 'import'
        CHECK (kind IN ('import','chapters','analyze','match')),
    priority smallint NOT NULL DEFAULT 0,
    attempts smallint NOT NULL DEFAULT 0,
    available_at timestamptz NOT NULL DEFAULT now(),
    requested_at timestamptz NOT NULL DEFAULT now(),
    -- A transient opening failure need not repeat a completed tail read.
    -- Only the same physical observation can resume a partial analysis.
    opening_retry_stamp text,
    failure text
);
CREATE INDEX playback_marker_ready ON playback_marker_jobs
    (library_id, priority DESC, available_at, file_id) WHERE attempts < 4;

CREATE FUNCTION ferrex.marker_work_allowed(policy jsonb) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT NOT coalesce((policy->>'paused')::boolean,false)
       AND CASE WHEN lo < hi THEN h>=lo AND h<hi
                WHEN lo > hi THEN h>=lo OR h<hi
                ELSE true END
    FROM (SELECT (policy->>'from_hour')::int AS lo,
                 (policy->>'until_hour')::int AS hi,
                 extract(hour FROM now() AT TIME ZONE 'UTC') AS h) t;
$$;

-- Enroll new or changed video only. A migration never implicitly starts a
-- read of the existing library. The FK also cancels work for removed files.
CREATE FUNCTION ferrex.queue_playback_markers() RETURNS trigger
LANGUAGE plpgsql SET search_path = ferrex, pg_catalog AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF (OLD.file_path,OLD.media_id,OLD.library_id,OLD.media_type,
            OLD.file_size,OLD.fingerprint_device_id,OLD.fingerprint_inode,
            OLD.fingerprint_mtime_ms,OLD.fingerprint_weak_hash,
            OLD.technical_metadata->>'duration',OLD.is_available,OLD.tombstoned_at)
           IS NOT DISTINCT FROM
           (NEW.file_path,NEW.media_id,NEW.library_id,NEW.media_type,
            NEW.file_size,NEW.fingerprint_device_id,NEW.fingerprint_inode,
            NEW.fingerprint_mtime_ms,NEW.fingerprint_weak_hash,
            NEW.technical_metadata->>'duration',NEW.is_available,NEW.tombstoned_at)
        THEN RETURN NEW;
        END IF;
        UPDATE playback_markers SET stale=true, revision=gen_random_uuid()
          WHERE file_id=NEW.id;
        DELETE FROM playback_marker_features WHERE file_id=NEW.id;
        IF OLD.library_id IS DISTINCT FROM NEW.library_id THEN
            DELETE FROM playback_markers WHERE file_id=NEW.id;
            DELETE FROM playback_marker_themes WHERE original=NEW.id;
        END IF;
    END IF;
    IF NEW.media_type IN ('movie','episode') AND NEW.is_available AND NEW.tombstoned_at IS NULL THEN
        INSERT INTO playback_marker_jobs (file_id,library_id,available_at)
          VALUES (NEW.id,NEW.library_id,now()+interval '5 seconds')
          ON CONFLICT (file_id) DO UPDATE SET token=gen_random_uuid(),
            library_id=excluded.library_id,kind='import',priority=0,opening_retry_stamp=NULL,
            attempts=0,failure=NULL,requested_at=now(),
            available_at=excluded.available_at;
    ELSE
        DELETE FROM playback_marker_jobs WHERE file_id=NEW.id;
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER playback_markers_on_import
AFTER INSERT OR UPDATE OF file_path,media_id,library_id,media_type,file_size,
    fingerprint_device_id,fingerprint_inode,fingerprint_mtime_ms,
    fingerprint_weak_hash,technical_metadata,is_available,tombstoned_at
ON media_files FOR EACH ROW EXECUTE FUNCTION ferrex.queue_playback_markers();

-- Every path (reader, reviewer, worker) has to resolve an unambiguous
-- regular video. A multi-episode file needs its own range clock first.
CREATE VIEW ferrex.playback_marker_sources AS
SELECT f.id AS file_id, f.media_id, f.library_id, f.file_path, f.filename,
       f.file_size, (f.media_type='movie') AS is_movie, l.paths,
       e.series_id, e.season_number AS season, e.episode_number AS episode,
       ferrex.catalog_index_number(f.technical_metadata->>'duration') AS duration,
       EXISTS (SELECT FROM movie_keywords k WHERE f.media_type='movie'
           AND k.movie_id=f.media_id AND k.library_id=f.library_id
           AND regexp_replace(lower(k.name),'[^a-z]','','g')
               IN ('aftercreditsstinger','duringcreditsstinger','postcreditsscene',
                   'midcreditsscene')) AS warning
FROM media_files f
JOIN libraries l ON l.id=f.library_id AND l.enabled
    AND l.library_type IN ('movies','tvshows')
LEFT JOIN episode_references e ON f.media_type='episode' AND e.id=f.media_id
    AND (e.file_id=f.id OR EXISTS (SELECT FROM episode_file_memberships x
             WHERE x.file_id=f.id AND x.episode_id=e.id))
LEFT JOIN series s ON s.id=e.series_id AND s.library_id=f.library_id
WHERE f.is_available AND f.tombstoned_at IS NULL
    AND ((f.media_type='movie' AND l.library_type='movies' AND EXISTS (
            SELECT FROM movie_references m
              WHERE m.id=f.media_id AND m.library_id=f.library_id))
        OR (l.library_type='tvshows' AND s.id IS NOT NULL
            AND NOT EXISTS (SELECT FROM episode_file_memberships x
                WHERE x.file_id=f.id AND x.episode_id<>e.id)
            AND NOT EXISTS (SELECT FROM episode_references x
                WHERE x.file_id=f.id AND x.id<>e.id)));

-- Suspend a transferred opening immediately while its master is stale,
-- belongs to another season, or now covers multiple episodes. A normal
-- deletion leaves an independently approved signature on the series.
CREATE VIEW ferrex.playback_marker_live_themes AS
SELECT t.* FROM playback_marker_themes t
WHERE t.original IS NULL OR EXISTS (
    SELECT FROM playback_markers p
    JOIN playback_marker_sources s ON s.file_id=p.file_id AND s.media_id=p.media_id
    WHERE p.file_id=t.original AND NOT p.stale AND p.edited IS NOT NULL
      AND p.edit_stamp=p.source_stamp AND s.library_id=t.library_id
      AND s.series_id=t.series_id AND s.season=t.season
);

-- The compact player answer can use a transferred opening only while
-- the reviewed template still belongs to the same collection.
CREATE VIEW ferrex.playback_marker_active AS
SELECT f.*, m.revision, m.source_revision, m.source_stamp, m.duration_ms, m.published, p.policy,
       m.reports @> '[{"generated":true,"issue":"missed_scene"}]' AS template_held,
       t.id AS approved
FROM playback_marker_sources f
JOIN playback_markers m ON m.file_id=f.file_id AND m.media_id=f.media_id AND NOT m.stale
LEFT JOIN playback_marker_settings p ON p.library_id=f.library_id
LEFT JOIN playback_marker_live_themes t
  ON t.library_id=f.library_id AND t.series_id=f.series_id AND t.season=f.season
  AND t.id=NULLIF(m.published#>>'{template,theme_id}','')::uuid;

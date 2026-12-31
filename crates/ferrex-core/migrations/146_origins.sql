-- Titles can play from systems that other people run: a friend's server or a
-- provider. What such an origin lists stays apart from the library until an
-- administrator takes it in.
SET LOCAL search_path = ferrex, public;

CREATE TABLE ferrex.origins (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    kind text NOT NULL CHECK (kind IN ('peer', 'xtream')),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    -- Where it is. A login never stands here.
    address text NOT NULL CHECK (octet_length(address) BETWEEN 1 AND 24576),
    -- It was in this house when somebody connected it. One from outside must
    -- not lead this server to a machine at home later.
    home boolean NOT NULL DEFAULT false,
    -- Sealed with a key that no backup holds.
    login bytea,
    -- What it is used for. Live television has tables of its own.
    uses text[] NOT NULL DEFAULT '{on_demand}'
        CHECK (uses <@ ARRAY['on_demand', 'live']),
    enabled boolean NOT NULL DEFAULT true,
    -- The lowest comes first where several have the same title.
    position integer NOT NULL DEFAULT 0,
    -- Streams at once: what the origin allows, and what an administrator does.
    allowed_streams integer CHECK (allowed_streams > 0),
    stream_limit integer CHECK (stream_limit > 0),
    access_ends timestamptz,
    -- Why the last request failed, in the words of ferrex_sources::SourceError.
    trouble text,
    trouble_since timestamptz,
    answered_at timestamptz,
    -- What both owners compare before a friend's server lets this one in.
    code text,
    -- Goes up when a connection in use has to be made anew.
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    -- The row stays for the files that came from it. They keep their titles,
    -- and with them what people watched.
    removed_at timestamptz,
    CHECK ((trouble IS NULL) = (trouble_since IS NULL)),
    CHECK (removed_at IS NULL OR login IS NULL)
);
CREATE UNIQUE INDEX origins_by_name
    ON ferrex.origins (lower(btrim(name))) WHERE removed_at IS NULL;

-- One look through the catalogue of an origin.
CREATE TABLE ferrex.origin_refreshes (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    origin_id uuid NOT NULL REFERENCES ferrex.origins(id) ON DELETE CASCADE,
    began_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    result text CHECK (result IN ('completed', 'failed', 'stopped')),
    trouble text,
    listed integer NOT NULL DEFAULT 0,
    -- Entries that made no sense.
    unreadable integer NOT NULL DEFAULT 0,
    added integer NOT NULL DEFAULT 0,
    withdrawn integer NOT NULL DEFAULT 0,
    -- The origin suddenly listed far less than before. Nothing was withdrawn,
    -- because that is more often a fault than a decision.
    held_back integer NOT NULL DEFAULT 0,
    CHECK ((ended_at IS NULL) = (result IS NULL))
);
CREATE INDEX origin_refreshes_recent
    ON ferrex.origin_refreshes (origin_id, began_at DESC);

CREATE TABLE ferrex.origin_sections (
    origin_id uuid NOT NULL REFERENCES ferrex.origins(id) ON DELETE CASCADE,
    holds text NOT NULL CHECK (holds IN ('films', 'series')),
    key text NOT NULL CHECK (octet_length(key) BETWEEN 1 AND 256),
    name text NOT NULL,
    -- In the origin's own order.
    position integer NOT NULL,
    PRIMARY KEY (origin_id, holds, key)
);

-- One line of an origin's catalogue. Only administrators see it.
CREATE TABLE ferrex.origin_offers (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    origin_id uuid NOT NULL REFERENCES ferrex.origins(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('film', 'series', 'episode')),
    -- The origin's own name for it.
    key text NOT NULL CHECK (octet_length(key) BETWEEN 1 AND 256),
    series_id uuid REFERENCES ferrex.origin_offers(id) ON DELETE CASCADE,
    season smallint CHECK (season >= 0),
    episode smallint CHECK (episode >= 0),
    -- As the origin writes it, and what Ferrex reads in that.
    name text NOT NULL,
    title text NOT NULL,
    year smallint,
    released date,
    language text,
    cut text,
    height integer CHECK (height > 0),
    hdr boolean NOT NULL DEFAULT false,
    adult boolean NOT NULL DEFAULT false,
    sections text[] NOT NULL DEFAULT '{}',
    -- Who the origin says it is. That can be wrong.
    tmdb_claim bigint CHECK (tmdb_claim > 0),
    imdb_claim text,
    -- Container, running time and tracks, as far as the origin says so.
    release jsonb NOT NULL DEFAULT '{}'
        CHECK (jsonb_typeof(release) = 'object'),
    changed_at timestamptz,
    -- When the episodes of a series were read, which takes a request each.
    episodes_at timestamptz,
    first_seen timestamptz NOT NULL DEFAULT now(),
    withdrawn_at timestamptz,
    -- Who it is. `doubtful` waits for somebody to decide.
    matched text NOT NULL DEFAULT 'open'
        CHECK (matched IN
            ('open', 'renamed', 'found', 'chosen', 'doubtful', 'none')),
    tmdb_id bigint CHECK (tmdb_id > 0),
    -- The word of an administrator, which counts more than any rule.
    verdict text CHECK (verdict IN ('take', 'leave')),
    UNIQUE (origin_id, kind, key),
    CHECK ((matched IN ('found', 'chosen')) = (tmdb_id IS NOT NULL)),
    CHECK (CASE kind
        WHEN 'episode' THEN num_nonnulls(series_id, season, episode) = 3
        ELSE num_nonnulls(series_id, season, episode) = 0 END)
);
CREATE INDEX origin_offers_by_title
    ON ferrex.origin_offers (origin_id, kind, lower(title), id)
    WHERE withdrawn_at IS NULL;
CREATE INDEX origin_offers_by_words
    ON ferrex.origin_offers USING gin (title public.gin_trgm_ops);
CREATE INDEX origin_offers_by_section
    ON ferrex.origin_offers USING gin (sections);
CREATE INDEX origin_offers_by_series
    ON ferrex.origin_offers (series_id, season, episode)
    WHERE series_id IS NOT NULL;

-- What is taken from an origin by itself. Without a rule or a verdict,
-- nothing is.
CREATE TABLE ferrex.origin_rules (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    origin_id uuid NOT NULL REFERENCES ferrex.origins(id) ON DELETE CASCADE,
    holds text NOT NULL CHECK (holds IN ('films', 'series')),
    -- Where titles go that this server does not have yet. A source of a title
    -- that it has joins that title.
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    -- All of them, if this is empty.
    sections text[],
    languages text[],
    min_height integer CHECK (min_height > 0),
    adult boolean NOT NULL DEFAULT false,
    -- Takes titles too that the origin says too little about for the two above.
    unsure boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX origin_rules_by_origin ON ferrex.origin_rules (origin_id, holds);
CREATE INDEX origin_rules_by_library ON ferrex.origin_rules (library_id);

-- Whether an origin still means the same title. Its picture, its section and
-- the spelling around the title can change without that.
CREATE FUNCTION ferrex.is_same_offer(
    one ferrex.origin_offers, other ferrex.origin_offers
) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT (one.title, one.year, one.tmdb_claim, one.imdb_claim)
        IS NOT DISTINCT FROM
        (other.title, other.year, other.tmdb_claim, other.imdb_claim)
$$;

-- Whether a rule is about an offer, and would take it if the origin said
-- everything about it.
CREATE FUNCTION ferrex.origin_rule_covers(
    rule ferrex.origin_rules, offer ferrex.origin_offers
) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT (rule.sections IS NULL OR rule.sections && offer.sections)
       AND (rule.adult OR NOT offer.adult)
       AND (rule.languages IS NULL OR offer.language IS NULL
            OR offer.language = ANY(rule.languages))
       AND (rule.min_height IS NULL OR offer.height IS NULL
            OR offer.height >= rule.min_height)
$$;

CREATE FUNCTION ferrex.origin_rule_takes(
    rule ferrex.origin_rules, offer ferrex.origin_offers
) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT ferrex.origin_rule_covers(rule, offer)
       AND (rule.unsure OR (
            (rule.languages IS NULL OR offer.language IS NOT NULL)
            AND (rule.min_height IS NULL OR offer.height IS NOT NULL)))
$$;

-- Players play a file by its id, wherever it is. The path goes to all of them,
-- so that of a remote one is a made-up name.
ALTER TABLE ferrex.media_files
    ADD COLUMN origin_id uuid REFERENCES ferrex.origins(id),
    ADD COLUMN offer_id uuid
        REFERENCES ferrex.origin_offers(id) ON DELETE SET NULL,
    ADD CONSTRAINT media_files_remote_path
        CHECK ((origin_id IS NOT NULL) = (file_path ^@ 'ferrex-source:')),
    ADD CONSTRAINT media_files_remote_offer
        CHECK (offer_id IS NULL OR origin_id IS NOT NULL);
CREATE INDEX media_files_by_origin
    ON ferrex.media_files (origin_id, id) WHERE origin_id IS NOT NULL;
CREATE UNIQUE INDEX media_files_by_offer
    ON ferrex.media_files (offer_id) WHERE offer_id IS NOT NULL;

-- The path of a remote file names its offer, and that is all it says. So
-- whoever stores the file, by a scan's code or any other, needs only the path.
CREATE FUNCTION ferrex.bind_remote_file() RETURNS trigger
LANGUAGE plpgsql SET search_path = ferrex, pg_catalog AS $$
DECLARE
    offered uuid := substring(
        NEW.file_path FROM '\[([0-9a-f-]{36})\]\.[a-z0-9]{1,8}$')::uuid;
BEGIN
    IF NEW.origin_id IS NULL THEN
        SELECT origin_id, id INTO NEW.origin_id, NEW.offer_id
          FROM ferrex.origin_offers WHERE id = offered;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'a remote file without its offer'
                USING ERRCODE = '23503';
        END IF;
    END IF;
    -- People see the name of a file, and the number means nothing to them.
    NEW.filename := regexp_replace(
        NEW.filename, ' \[[0-9a-f-]{36}\](\.[a-z0-9]{1,8})$', '\1');
    RETURN NEW;
END $$;
CREATE TRIGGER bind_remote_file BEFORE INSERT ON ferrex.media_files
    FOR EACH ROW WHEN (NEW.file_path ^@ 'ferrex-source:')
    EXECUTE FUNCTION ferrex.bind_remote_file();

-- Which of two files of a title plays when another one arrives. That is the
-- new one, as after a scan. But what an origin has never takes the place of a
-- file of this server, nor that of an origin which comes first.
CREATE FUNCTION ferrex.file_that_plays(playing uuid, arrived uuid)
RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN EXISTS (
        SELECT FROM ferrex.media_files mine
        LEFT JOIN ferrex.origins first ON first.id = mine.origin_id
        JOIN ferrex.media_files theirs ON theirs.id = arrived
        JOIN ferrex.origins second ON second.id = theirs.origin_id
        WHERE mine.id = playing AND mine.is_available
          AND (mine.origin_id IS NULL OR first.position <= second.position)
    ) THEN playing ELSE arrived END
$$;

-- Openings and credits are found by reading a file from end to end. Nobody
-- does that to a file that others have, so none of them waits for it either.
DROP TRIGGER playback_markers_on_import ON ferrex.media_files;
CREATE TRIGGER playback_markers_on_import
AFTER INSERT OR UPDATE OF file_path, media_id, library_id, media_type,
    file_size, fingerprint_device_id, fingerprint_inode, fingerprint_mtime_ms,
    fingerprint_weak_hash, technical_metadata, is_available, tombstoned_at
ON ferrex.media_files FOR EACH ROW WHEN (NEW.origin_id IS NULL)
EXECUTE FUNCTION ferrex.queue_playback_markers();

-- As it was in 140, for files of this server only.
CREATE OR REPLACE VIEW ferrex.playback_marker_sources AS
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
WHERE f.is_available AND f.tombstoned_at IS NULL AND f.origin_id IS NULL
    AND ((f.media_type='movie' AND l.library_type='movies' AND EXISTS (
            SELECT FROM movie_references m
              WHERE m.id=f.media_id AND m.library_id=f.library_id))
        OR (l.library_type='tvshows' AND s.id IS NOT NULL
            AND NOT EXISTS (SELECT FROM episode_file_memberships x
                WHERE x.file_id=f.id AND x.episode_id<>e.id)
            AND NOT EXISTS (SELECT FROM episode_references x
                WHERE x.file_id=f.id AND x.id<>e.id)));

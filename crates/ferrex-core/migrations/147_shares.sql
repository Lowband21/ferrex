-- What this server lets other servers use. A share is for one of them and goes
-- one way. For the other way, the other server has a share of its own.
SET LOCAL search_path = ferrex, public;

CREATE TABLE ferrex.shares (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    -- What the owner calls it.
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    -- What this server calls itself there.
    own_name text NOT NULL CHECK (length(btrim(own_name)) BETWEEN 1 AND 80),
    -- The hash of the secret in the invitation. It is gone once it was used.
    invitation bytea UNIQUE,
    invitation_ends timestamptz,
    -- The key that the other server calls with. Nobody else has it.
    caller text UNIQUE,
    -- What the other server calls itself, which proves nothing.
    caller_name text,
    -- The digits that both owners compare, once the two servers have agreed on
    -- them. Until then: what the other server has bound itself to, and this
    -- one's half. It gets a few tries, so that nobody can look for a match.
    code text,
    caller_seal text,
    half text,
    tries smallint NOT NULL DEFAULT 0,
    asked_at timestamptz,
    agreed_at timestamptz,
    agreed_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    paused boolean NOT NULL DEFAULT false,
    -- Streams at once, and different people who may watch.
    streams integer NOT NULL DEFAULT 2 CHECK (streams > 0),
    viewers integer CHECK (viewers > 0),
    max_height integer CHECK (max_height > 0),
    ends_at timestamptz,
    ended_at timestamptz,
    ended_by_them boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    CHECK ((invitation IS NULL) = (invitation_ends IS NULL)),
    CHECK (caller IS NULL OR asked_at IS NOT NULL),
    CHECK (invitation IS NULL OR caller IS NULL),
    CHECK (agreed_at IS NULL OR asked_at IS NOT NULL OR ended_at IS NOT NULL),
    -- What has ended lets nobody in, and leaves the key free for a new share.
    CHECK (ended_at IS NULL OR (caller IS NULL AND invitation IS NULL))
);

CREATE TABLE ferrex.share_libraries (
    share_id uuid NOT NULL REFERENCES ferrex.shares(id) ON DELETE CASCADE,
    library_id uuid NOT NULL
        REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (share_id, library_id)
);

-- Whatever somebody puts into one of these later is shared as well.
CREATE TABLE ferrex.share_collections (
    share_id uuid NOT NULL REFERENCES ferrex.shares(id) ON DELETE CASCADE,
    collection_id uuid NOT NULL
        REFERENCES ferrex.collection_definitions(id) ON DELETE CASCADE,
    PRIMARY KEY (share_id, collection_id)
);

-- Titles that are part of a share or not, whatever the two above say.
CREATE TABLE ferrex.share_titles (
    share_id uuid NOT NULL REFERENCES ferrex.shares(id) ON DELETE CASCADE,
    film_id uuid REFERENCES ferrex.movie_references(id) ON DELETE CASCADE,
    series_id uuid REFERENCES ferrex.series(id) ON DELETE CASCADE,
    shared boolean NOT NULL,
    CHECK (num_nonnulls(film_id, series_id) = 1),
    UNIQUE (share_id, film_id),
    UNIQUE (share_id, series_id)
);

-- Everybody who has watched, by the name that the other server made up.
CREATE TABLE ferrex.share_viewers (
    share_id uuid NOT NULL REFERENCES ferrex.shares(id) ON DELETE CASCADE,
    alias text NOT NULL CHECK (alias ~ '^[A-Za-z0-9_-]{8,64}$'),
    first_seen timestamptz NOT NULL DEFAULT now(),
    last_seen timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (share_id, alias)
);

-- What was watched. It keeps the name of a title that is gone since.
CREATE TABLE ferrex.share_plays (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    share_id uuid NOT NULL REFERENCES ferrex.shares(id) ON DELETE CASCADE,
    alias text NOT NULL,
    file_id uuid NOT NULL,
    title text NOT NULL,
    began_at timestamptz NOT NULL DEFAULT now(),
    last_at timestamptz NOT NULL DEFAULT now(),
    bytes bigint NOT NULL DEFAULT 0 CHECK (bytes >= 0)
);
CREATE INDEX share_plays_recent
    ON ferrex.share_plays (share_id, last_at DESC);
CREATE INDEX share_plays_of_viewer
    ON ferrex.share_plays (share_id, alias, file_id, last_at DESC);

-- What can be in a share at all: files of this server itself. What another
-- system lets this one use is not ours to pass on, and neither is what was
-- recorded from television. A private library is nobody's but its owner's.
CREATE VIEW ferrex.own_files AS
SELECT file.id, file.library_id, file.media_id, file.media_type,
       file.filename, file.file_path, file.file_size, file.updated_at,
       seen.technical_metadata AS metadata,
       ferrex.catalog_index_number(seen.technical_metadata ->> 'height')
           AS height
FROM ferrex.media_files file
JOIN ferrex.browse_video_files seen ON seen.id = file.id
JOIN ferrex.libraries library ON library.id = file.library_id
WHERE file.origin_id IS NULL AND file.is_available
  AND file.tombstoned_at IS NULL
  AND file.technical_metadata #> '{broadcast,recording}' IS NULL
  AND library.enabled AND library.private_owner_id IS NULL
  AND NOT EXISTS (
      SELECT FROM ferrex.trailers trailer WHERE trailer.file_id = file.id);

-- Collections that can be shared: those that somebody fills by hand and that
-- are not theirs alone.
CREATE VIEW ferrex.open_collections AS
SELECT id, title FROM ferrex.collection_definitions
WHERE kind = 'manual' AND visibility <> 'private'
  AND archived_at IS NULL AND deleted_at IS NULL;

CREATE VIEW ferrex.shared_collections AS
SELECT part.share_id, kept.id, kept.title, member.media_id
FROM ferrex.share_collections part
JOIN ferrex.open_collections kept ON kept.id = part.collection_id
JOIN ferrex.collection_manual_memberships member
  ON member.collection_id = kept.id
 AND member.media_type IN ('movie', 'series');

-- Whether a share has a film or a series in it.
CREATE FUNCTION ferrex.is_shared(share uuid, library uuid, film uuid, show uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT title.shared FROM ferrex.share_titles title
          WHERE title.share_id = share
            AND (title.film_id = film OR title.series_id = show)),
        EXISTS (SELECT FROM ferrex.share_libraries part
                 WHERE part.share_id = share AND part.library_id = library)
        OR EXISTS (SELECT FROM ferrex.shared_collections part
                    WHERE part.share_id = share
                      AND part.media_id = coalesce(film, show)))
$$;

-- Every file of a share under the key that the other server knows it by. A
-- film can have several files. An episode has the one that plays here too.
CREATE VIEW ferrex.shared_files AS
SELECT share.id AS share_id, file.id AS key, file.id AS file_id,
       'film'::text AS kind, film.id AS title_id, NULL::uuid AS series_id,
       NULL::smallint AS season, NULL::smallint AS episode, film.title
FROM ferrex.shares share
JOIN ferrex.own_files file ON file.media_type = 'movie'
 AND (share.max_height IS NULL OR file.height <= share.max_height)
JOIN ferrex.movie_references film
  ON film.id = file.media_id AND film.library_id = file.library_id
WHERE ferrex.is_shared(share.id, film.library_id, film.id, NULL)
UNION ALL
SELECT share.id, episode.id, file.id, 'episode', episode.id, show.id,
       episode.season_number, episode.episode_number, show.title
FROM ferrex.shares share
CROSS JOIN ferrex.series show
JOIN ferrex.episode_references episode ON episode.series_id = show.id
JOIN ferrex.own_files file ON file.id = episode.file_id
 AND (share.max_height IS NULL OR file.height <= share.max_height)
WHERE ferrex.is_shared(share.id, show.library_id, NULL, show.id);

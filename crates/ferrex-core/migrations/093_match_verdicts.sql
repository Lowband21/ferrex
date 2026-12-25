-- Where a path is inside its library. That stays the same when the disk of the
-- library is mounted elsewhere. Outside of all its folders, the path counts.
CREATE FUNCTION ferrex.place_in(library uuid, path text) RETURNS text
LANGUAGE sql STABLE STRICT PARALLEL SAFE
RETURN COALESCE(
    (
        SELECT substr(path, length(rtrim(folder, '/')) + 2)
        FROM ferrex.libraries known, unnest(known.paths) AS folder
        WHERE known.id = library
          AND starts_with(path, rtrim(folder, '/') || '/')
        ORDER BY length(folder) DESC
        LIMIT 1
    ),
    path
);

-- Where something at a place can be, because a library can have the same file
-- or folder on several disks.
CREATE FUNCTION ferrex.paths_at(library uuid, place text) RETURNS SETOF text
LANGUAGE sql STABLE PARALLEL SAFE ROWS 2 AS $$
    SELECT place WHERE starts_with(place, '/')
    UNION
    SELECT rtrim(folder, '/') || '/' || place
    FROM ferrex.libraries known, unnest(known.paths) AS folder
    WHERE known.id = library AND NOT starts_with(place, '/')
$$;

-- What people said about a title that Ferrex had wrong or was unsure of. It
-- comes before everything that names and files say, and the server also keeps
-- it outside the database (infra/keep in ferrex-server).
CREATE TABLE ferrex.match_verdicts (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    -- The file or the folder, inside its library. If the library has it on
    -- several disks, all of them have the same title.
    place text NOT NULL,
    -- Where that is on the server, as far as is known.
    path text NOT NULL,
    id uuid NOT NULL
        GENERATED ALWAYS AS (ferrex.place_id(library_id, path)) STORED,
    -- What was said last. To `ignore` something leaves its title as it is, no
    -- matter whether somebody chose that before.
    verdict text NOT NULL CHECK (verdict IN ('choose','confirm','ignore')),
    -- The title that somebody chose at TMDB, for a film or a series.
    subject text CHECK (subject IN ('film','series')),
    tmdb_id bigint,
    title text,
    year integer,
    -- What the name of a film's file says, such as `dune 1984`. Another file
    -- beside it whose name says the same is the same film. This is missing if
    -- somebody had decided about one of the others before, because then the
    -- decision is about this file only.
    says text,
    -- An ignored file, as it was then.
    file_size bigint,
    file_modified bigint,
    -- The title at TMDB that it had before.
    was bigint,
    -- Everything else that it takes to go back.
    before jsonb,
    decided_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    decided_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (library_id, place),
    CHECK (tmdb_id IS NOT NULL OR verdict = 'ignore'),
    CHECK ((tmdb_id IS NULL) = (subject IS NULL))
);

CREATE UNIQUE INDEX match_verdicts_id ON ferrex.match_verdicts (id);
CREATE INDEX match_verdicts_latest
    ON ferrex.match_verdicts (decided_at DESC, id DESC);

CREATE TRIGGER kept_changed
AFTER INSERT OR DELETE OR TRUNCATE OR UPDATE OF
    library_id, place, verdict, subject, tmdb_id, title, year, says,
    file_size, file_modified, was, decided_by, decided_at
ON ferrex.match_verdicts
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

-- A library can get a folder above or below the one that it had. Files that are
-- still where they were have another place in it then.
CREATE FUNCTION ferrex.match_verdicts_placed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.match_verdicts said
    SET place = moved.place
    FROM (
        SELECT DISTINCT ON (here.place) known.path, here.place
        FROM ferrex.match_verdicts known,
             ferrex.place_in(NEW.id, known.path) AS here(place)
        WHERE known.library_id = NEW.id AND here.place <> known.path
        ORDER BY here.place, known.decided_at DESC
    ) moved
    WHERE said.library_id = NEW.id AND said.path = moved.path
      AND said.place <> moved.place
      AND NOT EXISTS (
          SELECT
          FROM ferrex.match_verdicts other
          WHERE other.library_id = NEW.id AND other.place = moved.place
      );
    RETURN NULL;
END $$;

CREATE TRIGGER match_verdicts_placed
AFTER UPDATE OF paths ON ferrex.libraries
FOR EACH ROW WHEN (OLD.paths IS DISTINCT FROM NEW.paths)
EXECUTE FUNCTION ferrex.match_verdicts_placed();

-- Every path that a decision counts for.
CREATE VIEW ferrex.match_verdict_paths AS
SELECT ferrex.place_id(said.library_id, one.path) AS id, said.verdict
FROM ferrex.match_verdicts said
CROSS JOIN LATERAL (
    SELECT said.path
    UNION
    SELECT ferrex.paths_at(said.library_id, said.place)
) AS one(path);

-- A problem goes by its place too, like a decision about a title.
CREATE INDEX media_problems_place
    ON ferrex.media_problems (ferrex.place_id(library_id, path))
    WHERE resolved_at IS NULL;

-- Every file and folder that somebody should look at, once each. What somebody
-- has decided already is not in here.
CREATE VIEW ferrex.review_open AS
WITH worst AS (
    -- Without its series, an episode has no problem of its own.
    SELECT DISTINCT ON (library_id, path)
           ferrex.place_id(library_id, path) AS id, library_id, path, code,
           first_seen,
           CASE WHEN kind IN ('unreadable','folder') THEN 'unreadable'
                WHEN kind IN ('unmatched','ambiguous') THEN 'unmatched'
                ELSE 'details'
           END AS section
    FROM ferrex.media_problems
    WHERE resolved_at IS NULL AND code <> 'series_unresolved'
    ORDER BY library_id, path, array_position(
        ARRAY[
            'unreadable','folder','unmatched','ambiguous','internal',
            'metadata','artwork'
        ],
        kind
    ), last_seen DESC
),
unsure AS (
    SELECT id, library_id, path, waits_since,
           CASE grade WHEN 'unmatched' THEN 'unmatched'
                ELSE 'doubtful'
           END AS section
    FROM ferrex.match_decisions decision
    WHERE waits_since IS NOT NULL
      -- A film that went away is remembered, in case that it comes back.
      AND NOT EXISTS (
          SELECT
          FROM ferrex.media_files file
          WHERE file.id = decision.file_id AND NOT file.is_available
      )
)
SELECT worst.id, worst.library_id, worst.path, worst.section, worst.code,
       worst.first_seen AS since
FROM worst
WHERE (
    -- Nobody can tell what is in a file that cannot be read.
    worst.section = 'unreadable'
    OR NOT EXISTS (SELECT FROM unsure WHERE unsure.id = worst.id)
)
AND NOT EXISTS (
    SELECT
    FROM ferrex.match_verdict_paths said
    WHERE said.id = worst.id
      AND (said.verdict = 'ignore' OR worst.section = 'unmatched')
)
UNION ALL
SELECT unsure.id, unsure.library_id, unsure.path, unsure.section, NULL,
       unsure.waits_since
FROM unsure
WHERE NOT EXISTS (
    SELECT FROM worst
    WHERE worst.id = unsure.id AND worst.section = 'unreadable'
)
AND NOT EXISTS (
    SELECT FROM ferrex.match_verdict_paths said WHERE said.id = unsure.id
);

-- When somebody who looks after the server last looked at all that.
CREATE TABLE ferrex.review_looked (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    at timestamptz NOT NULL
);

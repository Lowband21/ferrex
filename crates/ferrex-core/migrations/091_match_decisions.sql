-- Names a file or a folder of a library. The name stays the same for as long
-- as it is there, whatever is found out about it.
CREATE FUNCTION ferrex.place_id(library uuid, path text) RETURNS uuid
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
RETURN md5(library::text || ':' || path)::uuid;

-- Which title each film file and each folder of a series has, and why. There
-- is one row for each, and it is written anew when it is decided again.
CREATE TABLE ferrex.match_decisions (
    id uuid PRIMARY KEY
        GENERATED ALWAYS AS (ferrex.place_id(library_id, path)) STORED,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    subject text NOT NULL CHECK (subject IN ('film','series')),
    -- The file of a film or the folder of a series.
    path text NOT NULL,
    -- Only for a film, and only once it is in the library.
    file_id uuid REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    -- The film or the series, once it is in the library.
    media_id uuid,
    -- What the name, the folder and the files beside it say, and later how long
    -- the film is and what is spoken in it.
    said jsonb NOT NULL,
    -- The chosen title first, then up to seven others.
    candidates jsonb NOT NULL,
    -- Its number at TMDB.
    chosen bigint,
    how text NOT NULL CHECK (how IN (
        'correction','id','kept','title_and_year','title_and_near_year',
        'title_only','other_title','none','tie'
    )),
    grade text NOT NULL CHECK (grade IN (
        'sure','likely','doubtful','unmatched'
    )),
    reasons text[] NOT NULL,
    decided_at timestamptz NOT NULL DEFAULT now(),
    -- Since when somebody should look at it. To decide the same thing again
    -- does not start anew.
    waits_since timestamptz,
    -- Somebody looked into the file. That takes longer than a scan may take.
    measured boolean NOT NULL,
    -- The catalog was asked for everything that tells the candidates apart.
    compared boolean NOT NULL,
    CHECK ((chosen IS NULL) = (grade = 'unmatched')),
    CHECK ((waits_since IS NULL) = (grade IN ('sure','likely')))
);

CREATE INDEX match_decisions_file ON ferrex.match_decisions (file_id)
    WHERE file_id IS NOT NULL;
CREATE INDEX match_decisions_media ON ferrex.match_decisions (media_id)
    WHERE media_id IS NOT NULL;
-- What people are asked about, the latest first.
CREATE INDEX match_decisions_open
    ON ferrex.match_decisions (waits_since DESC, id DESC)
    WHERE waits_since IS NOT NULL;
-- What the server still has to look into.
CREATE INDEX match_decisions_unmeasured ON ferrex.match_decisions (id)
    WHERE NOT measured;

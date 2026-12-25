-- Places in films, collections and channels name titles by id. Starting a
-- library over deletes every title in it, and so does deleting the library.
-- What had which id is kept here for a month, so that a title that a scan
-- finds again is still the same one for everybody.
CREATE TABLE ferrex.known_titles (
    kind text NOT NULL CHECK (
        kind IN ('library','movie','series','season','episode','file')
    ),
    -- What it is found by again: the library and the TMDB id, the series and
    -- its numbers, the path of a file, or what a library was made of.
    key text NOT NULL,
    id uuid NOT NULL,
    since timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kind, key)
);
CREATE INDEX known_titles_since ON ferrex.known_titles (since);

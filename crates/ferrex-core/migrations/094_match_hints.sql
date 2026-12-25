-- Which title lies in which folder, as the program knows that put it there:
-- somebody chose the title in it before it was downloaded. Most programs are
-- asked again every day, so losing this does little harm.
CREATE TABLE ferrex.match_hints (
    -- The folder of a film or a series as the scanner writes it down, or the
    -- file of a film that has no folder of its own.
    path text PRIMARY KEY,
    -- The connection that says so.
    program text NOT NULL,
    tmdb_id bigint CHECK (tmdb_id > 0),
    tvdb_id bigint CHECK (tvdb_id > 0),
    imdb_id text,
    told_at timestamp with time zone NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(tmdb_id, tvdb_id, imdb_id) > 0)
);
CREATE INDEX match_hints_program ON ferrex.match_hints (program);

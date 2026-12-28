-- The trailers among the files of the libraries. Each of them belongs to a film
-- or a series, and is never one itself. It plays like any other file, by the
-- row that it has in media_files.
CREATE TABLE ferrex.trailers (
    file_id uuid PRIMARY KEY
        REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    -- The folder whose scan found it. Once that scan finds it no longer, it is
    -- gone.
    seen_in text NOT NULL,
    -- What it belongs to: everything in this folder, or the film in the file
    -- with this name, which is without its ending here.
    beside text,
    -- The film at TMDB that the file was taken for, until its length or somebody
    -- said what it is. Its name does not say it, so scans go by this.
    tmdb_id bigint
);

CREATE INDEX trailers_seen_in ON ferrex.trailers (library_id, seen_in);
CREATE INDEX trailers_beside ON ferrex.trailers (library_id, beside);
CREATE INDEX trailers_film ON ferrex.trailers (library_id, tmdb_id)
    WHERE tmdb_id IS NOT NULL;

-- Somebody can also say of a film file that it is a trailer. The title is that
-- of its film then, if there is one.
ALTER TABLE ferrex.match_verdicts
    DROP CONSTRAINT match_verdicts_verdict_check,
    ADD CONSTRAINT match_verdicts_verdict_check
        CHECK (verdict IN ('choose','confirm','ignore','trailer')),
    DROP CONSTRAINT match_verdicts_check,
    ADD CONSTRAINT match_verdicts_check
        CHECK (tmdb_id IS NOT NULL OR verdict IN ('ignore','trailer'));

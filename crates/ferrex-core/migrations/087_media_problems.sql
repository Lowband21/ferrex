-- Files and folders that a scan could not use, and why. There is one row for
-- each place and reason. It is solved, not deleted, and opens again if the same
-- thing comes back.
CREATE TABLE ferrex.media_problems (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    path text NOT NULL,
    -- The parent folder. A scan of a folder asks for the problems in it.
    folder text NOT NULL GENERATED ALWAYS AS (regexp_replace(path, '/[^/]*$', '')) STORED,
    media_file_id uuid REFERENCES ferrex.media_files(id) ON DELETE SET NULL,
    code text NOT NULL,
    kind text NOT NULL CHECK (kind IN (
        'unreadable','unmatched','ambiguous','metadata','artwork','folder','internal'
    )),
    message text NOT NULL,
    -- Queue key of the job that says so. The problem is solved when that job
    -- ends well without saying so again.
    source text NOT NULL,
    -- True if the job itself ended well and only found this, such as a folder
    -- scan that had to leave out a file.
    finding boolean NOT NULL,
    last_run_id uuid REFERENCES ferrex.library_scan_runs(scan_id) ON DELETE SET NULL,
    first_seen timestamptz NOT NULL DEFAULT now(),
    last_seen timestamptz NOT NULL DEFAULT now(),
    occurrences integer NOT NULL DEFAULT 1 CHECK (occurrences > 0),
    resolved_at timestamptz,
    UNIQUE (library_id, path, code)
);

-- The queue looks here whenever a job ends, so both stay small.
CREATE INDEX media_problems_open_source ON ferrex.media_problems (source)
    WHERE resolved_at IS NULL;
CREATE INDEX media_problems_open_folder ON ferrex.media_problems (library_id, folder)
    WHERE resolved_at IS NULL;
CREATE INDEX media_problems_latest ON ferrex.media_problems (last_seen DESC, id DESC);
CREATE INDEX media_problems_media_file ON ferrex.media_problems (media_file_id)
    WHERE media_file_id IS NOT NULL;
CREATE INDEX media_problems_last_run ON ferrex.media_problems (last_run_id)
    WHERE last_run_id IS NOT NULL;

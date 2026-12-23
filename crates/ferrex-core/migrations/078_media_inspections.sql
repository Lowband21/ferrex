-- What inspecting each video file found: its tracks, its HDR format and where
-- it can be entered. A row describes one version of a file, by size and
-- modification time, and is replaced when either changes. Everything here can
-- be read from the files again.
CREATE TABLE ferrex.media_inspections (
    media_file_id uuid PRIMARY KEY
        REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    source_size bigint NOT NULL,
    source_modified_ms bigint NOT NULL,
    -- Rows from an older inspector are written again in the background.
    facts_version integer NOT NULL,
    -- False while reading the whole file could still add its keyframes.
    complete boolean NOT NULL,
    -- NULL when the file could not be understood.
    facts jsonb,
    -- Compact list of keyframes, in ferrex-transcode's own encoding.
    keyframes bytea,
    failure text,
    -- NULL after a failure means: not before the file or the inspector changes.
    retry_at timestamp with time zone,
    inspected_at timestamp with time zone NOT NULL DEFAULT now(),
    CHECK ((facts IS NULL) = (failure IS NOT NULL))
);

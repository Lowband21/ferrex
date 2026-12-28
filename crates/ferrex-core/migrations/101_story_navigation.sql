-- A recovery can narrow which playback is safe to use as a reminder.
-- Keep both the original observation and ordinary progress intact.
ALTER TABLE ferrex.story_coverage
    ADD COLUMN withheld int8multirange NOT NULL DEFAULT '{}';

-- One deliberate position per enrolled viewer and title. There is no
-- button log, device identifier or attempt to infer who was present.
CREATE TABLE ferrex.story_anchors (
    account_id uuid NOT NULL,
    generation uuid NOT NULL,
    library_id uuid NOT NULL,
    title_id uuid NOT NULL,
    is_movie boolean NOT NULL,
    file_id uuid NOT NULL REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    revision text NOT NULL CHECK (length(revision) = 64),
    position_ms bigint NOT NULL CHECK (position_ms >= 0 AND position_ms < 604800000),
    PRIMARY KEY (account_id, library_id, title_id, is_movie),
    FOREIGN KEY (account_id, generation)
        REFERENCES ferrex.story_viewers(account_id, generation) ON DELETE CASCADE
);
CREATE INDEX story_anchors_file ON ferrex.story_anchors(file_id);

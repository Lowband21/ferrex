-- No viewer is enrolled by default. A fresh opt-in creates a new generation
-- so late packets from an earlier enrollment cannot re-create deleted history.
CREATE TABLE ferrex.story_viewers (
    account_id uuid PRIMARY KEY REFERENCES ferrex.users(id) ON DELETE CASCADE,
    generation uuid NOT NULL DEFAULT uuidv7(),
    UNIQUE (account_id, generation)
);

-- Ranges use the source file's presentation clock. PostgreSQL's multirange
-- union coalesces adjacent reports without filling even a one millisecond gap.
-- The ordinary watch ledger is independent of this optional history.
CREATE TABLE ferrex.story_coverage (
    account_id uuid NOT NULL,
    generation uuid NOT NULL,
    file_id uuid NOT NULL REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    revision text NOT NULL CHECK (length(revision) = 64),
    played int8multirange NOT NULL CHECK (
        NOT isempty(played) AND lower(played) >= 0 AND upper(played) IS NOT NULL
    ),
    PRIMARY KEY (account_id, file_id),
    FOREIGN KEY (account_id, generation)
        REFERENCES ferrex.story_viewers(account_id, generation) ON DELETE CASCADE
);
CREATE INDEX story_coverage_file ON ferrex.story_coverage(file_id);

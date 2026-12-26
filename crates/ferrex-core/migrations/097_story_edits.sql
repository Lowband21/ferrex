-- Explicitly authored instructions and their independent viewing clock.
-- Disabling story history removes these with the rest of the enrollment.
CREATE TABLE ferrex.story_edits (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    account_id uuid NOT NULL,
    generation uuid NOT NULL,
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 120),
    document jsonb NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    file_ids uuid[] NOT NULL CHECK (cardinality(file_ids) BETWEEN 1 AND 64),
    revisions text[] NOT NULL CHECK (cardinality(file_ids) = cardinality(revisions)),
    duration_ms bigint NOT NULL CHECK (duration_ms BETWEEN 0 AND 43200000),
    position_ms bigint NOT NULL DEFAULT 0 CHECK (position_ms BETWEEN 0 AND duration_ms),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    has_links boolean NOT NULL,
    FOREIGN KEY (account_id, generation)
        REFERENCES ferrex.story_viewers(account_id, generation) ON DELETE CASCADE
);

CREATE INDEX story_edits_by_viewer ON ferrex.story_edits (account_id, id DESC);

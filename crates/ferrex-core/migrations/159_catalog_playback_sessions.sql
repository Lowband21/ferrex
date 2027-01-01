-- An item's library bookmark follows the latest playback which actually
-- reports progress. A prefetched resource has no effect on that bookmark.
-- A second renderer retains its own receipt sequence and listening history.
CREATE SEQUENCE ferrex.catalog_resume_sequence;

-- Existing grants have no starting revision. They keep their original
-- compare-and-swap check until the next open. No past receipts are changed.
ALTER TABLE ferrex.catalog_leases
    ADD COLUMN progress_revision bigint CHECK (progress_revision >= 0),
    ADD COLUMN resume_rank bigint NOT NULL DEFAULT 0 CHECK (resume_rank >= 0);

ALTER TABLE ferrex.catalog_positions
    ADD COLUMN resume_rank bigint NOT NULL DEFAULT 0 CHECK (resume_rank >= 0);

-- Manual and offline saves keep using the edition revision. A successful
-- save also fences a delayed checkpoint from an earlier player.
ALTER TABLE ferrex.catalog_positions ALTER COLUMN resume_rank
    SET DEFAULT nextval('ferrex.catalog_resume_sequence');

-- An empty database can recover a confirmed overlay on the next scan.
-- These are comparisons only. A kept path must never trigger a file read.
CREATE TABLE ferrex.catalog_deferred_matches (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    source_id uuid NOT NULL,
    root_path text NOT NULL,
    relative_path text NOT NULL,
    byte_len bigint NOT NULL CHECK (byte_len>=0),
    modified_ns bigint NOT NULL,
    file_key text,
    input_kind text NOT NULL,
    correction jsonb NOT NULL CHECK (jsonb_typeof(correction)='object' AND correction<>'{}'::jsonb),
    PRIMARY KEY(library_id,source_id)
);
CREATE INDEX catalog_deferred_stamps ON ferrex.catalog_deferred_matches
    (library_id,byte_len,modified_ns);

-- A metadata scan should not rewrite the recovery file for every song.
CREATE TRIGGER kept_profile AFTER UPDATE OF anime_profile ON ferrex.libraries
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();
CREATE TRIGGER kept_edits AFTER UPDATE OF correction ON ferrex.catalog_review_sources
FOR EACH ROW WHEN (OLD.correction IS DISTINCT FROM NEW.correction)
EXECUTE FUNCTION ferrex.kept_changed();
CREATE TRIGGER kept_deletions AFTER DELETE ON ferrex.catalog_review_sources
FOR EACH ROW WHEN (OLD.correction<>'{}'::jsonb)
EXECUTE FUNCTION ferrex.kept_changed();

CREATE FUNCTION ferrex.kept_asset_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT FROM ferrex.catalog_local_bindings b
               JOIN ferrex.catalog_review_sources r ON r.library_id=b.library_id AND r.item_id=b.item_id
                WHERE b.library_id=NEW.library_id AND b.asset_id=NEW.id AND r.correction<>'{}'::jsonb)
    THEN
        NOTIFY ferrex_kept;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER kept_moved AFTER UPDATE ON ferrex.catalog_assets
FOR EACH ROW WHEN (
    (NEW.root_path,NEW.relative_path,NEW.byte_len,NEW.modified_ns,NEW.file_key)
    IS DISTINCT FROM (OLD.root_path,OLD.relative_path,OLD.byte_len,OLD.modified_ns,OLD.file_key)
) EXECUTE FUNCTION ferrex.kept_asset_changed();

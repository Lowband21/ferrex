-- A root cannot also feed a library for another audience. Existing pairs of
-- overlapping film roots remain untouched during the coordinated migration.
-- New local roots are canonicalized by the service before registration.
CREATE FUNCTION ferrex.catalog_check_library_roots() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE local_source boolean;
BEGIN
    IF TG_OP='UPDATE' AND NEW.paths IS NOT DISTINCT FROM OLD.paths THEN
        RETURN NEW;
    END IF;
    local_source := NEW.library_type NOT IN ('movies','tvshows');
    PERFORM pg_advisory_xact_lock(1178947672, 77);
    IF (local_source AND (
        cardinality(NEW.paths) NOT BETWEEN 1 AND 64
        OR EXISTS (SELECT FROM unnest(NEW.paths) path
                   WHERE path IS NULL OR path !~ '^/' OR path ~ '(^|/)[.][.]?(/|$)|//|/$')
        OR EXISTS (
            SELECT FROM unnest(NEW.paths) WITH ORDINALITY AS x(path,i)
             CROSS JOIN unnest(NEW.paths) WITH ORDINALITY AS y(path,j)
             WHERE x.i<>y.j AND starts_with(x.path || '/', y.path || '/')
        )
    )) OR EXISTS (
        SELECT FROM ferrex.libraries l CROSS JOIN unnest(l.paths) old_path
              CROSS JOIN unnest(NEW.paths) new_path
         WHERE l.id<>NEW.id AND (local_source OR l.library_type NOT IN ('movies','tvshows'))
           AND (starts_with(rtrim(old_path,'/') || '/', rtrim(new_path,'/') || '/')
             OR starts_with(rtrim(new_path,'/') || '/', rtrim(old_path,'/') || '/'))
    ) THEN
        RAISE EXCEPTION 'unavailable library roots' USING ERRCODE='23514', CONSTRAINT='catalog_library_roots';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER catalog_check_library_roots BEFORE INSERT OR UPDATE OF paths ON ferrex.libraries
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_check_library_roots();

-- A newer scan supersedes all unpublished work from an older one, including
-- its missing-file decisions. Only complete listings may start a grace period.
CREATE TABLE ferrex.catalog_scans (
    library_id uuid PRIMARY KEY REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    generation bigint NOT NULL CHECK (generation>0),
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    completed_at timestamptz
);

ALTER TABLE ferrex.catalog_assets
    ADD COLUMN seen_generation bigint NOT NULL DEFAULT 0,
    ADD COLUMN embedded_title text,
    ADD COLUMN embedded_artist text,
    ADD COLUMN embedded_album text,
    ADD COLUMN attached_picture integer CHECK (attached_picture>=0);

CREATE INDEX catalog_assets_by_scan ON ferrex.catalog_assets(library_id,seen_generation);
CREATE TABLE ferrex.catalog_asset_locations (
    library_id uuid NOT NULL,
    asset_id uuid NOT NULL,
    root_path text NOT NULL,
    relative_path text NOT NULL,
    generation bigint NOT NULL,
    PRIMARY KEY(library_id,asset_id,generation),
    FOREIGN KEY(library_id,asset_id) REFERENCES ferrex.catalog_assets(library_id,id) ON DELETE CASCADE
);

-- Only a single-file automatic import owns an editable binding. Assets that
-- are subsequently curated into more complex editions remain resources.
CREATE TABLE ferrex.catalog_local_bindings (
    library_id uuid NOT NULL,
    asset_id uuid NOT NULL,
    item_id uuid NOT NULL,
    metadata_key text NOT NULL,
    dependencies text[] NOT NULL DEFAULT '{}',
    album text,
    PRIMARY KEY(library_id,asset_id),
    UNIQUE(library_id,item_id),
    FOREIGN KEY (library_id,asset_id) REFERENCES ferrex.catalog_assets(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_local_dependencies ON ferrex.catalog_local_bindings USING gin(dependencies);

ALTER TABLE ferrex.catalog_credits ADD COLUMN provenance text NOT NULL DEFAULT 'manual';
CREATE TABLE ferrex.catalog_uploads (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    site text NOT NULL,
    external_id text NOT NULL,
    channel_id text,
    playlist_id text,
    playlist_position integer CHECK (playlist_position>=0 AND playlist_id IS NOT NULL),
    PRIMARY KEY (library_id,item_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

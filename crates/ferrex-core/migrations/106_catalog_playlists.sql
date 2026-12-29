-- A playlist belongs to a library. Saved lists are scoped to a listener,
-- while an imported playlist is visible with the files that supplied it.
CREATE TABLE ferrex.catalog_playlists (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    id uuid NOT NULL DEFAULT uuidv7(),
    owner_id uuid REFERENCES ferrex.users(id) ON DELETE CASCADE,
    source_key text,
    seen_generation bigint,
    created_at timestamptz NOT NULL DEFAULT now(),
    changed_at timestamptz NOT NULL DEFAULT now(),
    missing_since timestamptz,
    name text NOT NULL CHECK (btrim(name) <> '' AND octet_length(name) <= 256),
    rule jsonb CHECK (jsonb_typeof(rule) = 'object'),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    PRIMARY KEY (library_id,id),
    UNIQUE (library_id,source_key),
    CHECK ((source_key IS NULL) <> (owner_id IS NULL)),
    CHECK (source_key IS NULL OR rule IS NULL)
);
CREATE INDEX catalog_playlists_owner ON ferrex.catalog_playlists(library_id,owner_id,id);

-- A distinct occurrence for every insertion. Reordering moves the occurrence
-- and does not rewrite the target or another list containing the same track.
CREATE TABLE ferrex.catalog_playlist_entries (
    library_id uuid NOT NULL,
    playlist_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    item_id uuid NOT NULL,
    position integer NOT NULL CHECK (position >= 0),
    PRIMARY KEY(library_id,playlist_id,id),
    UNIQUE(library_id,playlist_id,position) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(library_id,playlist_id) REFERENCES ferrex.catalog_playlists(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_playlists_item ON ferrex.catalog_playlist_entries(library_id,item_id);

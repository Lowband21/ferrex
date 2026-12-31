-- Additive occurrence storage. Keep every existing manual row, including its
-- video key, sparse position, primary key and attribution. Additional copies
-- and catalog entries share its position space under the definition row lock.
-- Media can disappear and return. A scan must never cascade-delete an entry.
CREATE TABLE ferrex.collection_occurrences (
    collection_id uuid NOT NULL REFERENCES ferrex.collection_definitions(id) ON DELETE CASCADE,
    id uuid PRIMARY KEY,
    library_id uuid NOT NULL,
    kind text NOT NULL CHECK (kind IN ('catalog','movie','series','season','episode')),
    target_id uuid NOT NULL,
    position_key numeric(38,19) NOT NULL CHECK (position_key >= 0),
    added_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    added_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(collection_id,position_key) DEFERRABLE INITIALLY DEFERRED
);

CREATE TABLE ferrex.collection_order_receipts (
    owner_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    operation_id uuid NOT NULL,
    payload_hash text NOT NULL,
    receipt jsonb NOT NULL,
    PRIMARY KEY (owner_id,operation_id)
);

CREATE VIEW ferrex.ordered_collection_entries AS
    SELECT collection_id,id,position_key,NULL::uuid AS library_id,
           media_type::text AS kind,media_id AS target_id
      FROM ferrex.collection_manual_memberships
    UNION ALL
    SELECT collection_id,id,position_key,library_id,kind,target_id
      FROM ferrex.collection_occurrences;

-- Compatibility projection, never a copied definition or another writer.
-- A playlist's library remains part of its address. Identity collisions
-- cannot silently choose an unrelated manual definition or another shelf.
CREATE VIEW ferrex.playlist_collection_entries AS
    SELECT playlist_id AS collection_id,id,library_id,item_id,position
      FROM ferrex.catalog_playlist_entries;

-- A read-only preflight for each *authorized* source. Compare ordered tuples,
-- including repeat identities and holes, in both directions. The expected
-- revision is captured by the caller before reading the projection.
CREATE FUNCTION ferrex.playlist_collection_matches(viewer uuid, shelf uuid, list_id uuid, expected bigint)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM ferrex.readable_playlists(viewer,shelf) p
        WHERE p.id=list_id AND p.revision=expected
          AND NOT EXISTS (SELECT FROM ferrex.collection_definitions WHERE id=p.id)
          AND NOT EXISTS (SELECT FROM ferrex.catalog_playlists WHERE id=p.id AND library_id<>shelf)
          AND NOT EXISTS (
            SELECT FROM (
                (SELECT id,item_id,position FROM ferrex.catalog_playlist_entries
                    WHERE library_id=shelf AND playlist_id=list_id
                 EXCEPT ALL
                 SELECT id,item_id,position FROM ferrex.playlist_collection_entries
                    WHERE library_id=shelf AND collection_id=list_id)
                UNION ALL
                (SELECT id,item_id,position FROM ferrex.playlist_collection_entries
                    WHERE library_id=shelf AND collection_id=list_id
                 EXCEPT ALL
                 SELECT id,item_id,position FROM ferrex.catalog_playlist_entries
                    WHERE library_id=shelf AND playlist_id=list_id)
            ) drift
          )
    )
$$;

-- A playlist is an ordered collection. Keep its audience and its revision
-- on collection_definitions. Opt-in is per source library so that adding a
-- song from a different Music library cannot silently authorize a new key.
CREATE TABLE ferrex.collection_listening (
    collection_id uuid PRIMARY KEY REFERENCES ferrex.collection_definitions(id) ON DELETE CASCADE,
    record_listens boolean NOT NULL DEFAULT true,
    libraries uuid[] NOT NULL DEFAULT '{}',
    last_change uuid,
    last_digest text,
    CHECK (array_position(libraries,NULL) IS NULL),
    CHECK ((last_change IS NULL) = (last_digest IS NULL))
);

CREATE FUNCTION ferrex.clear_collection_exports() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.visibility <> 'public' OR NEW.archived_at IS NOT NULL OR NEW.deleted_at IS NOT NULL
       OR NEW.owner_user_id IS DISTINCT FROM OLD.owner_user_id THEN
        UPDATE ferrex.collection_listening
           SET libraries='{}',last_change=NULL,last_digest=NULL
         WHERE collection_id=NEW.id AND cardinality(libraries)>0;
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER clear_collection_exports
    AFTER UPDATE OF visibility,archived_at,deleted_at,owner_user_id ON ferrex.collection_definitions
    FOR EACH ROW EXECUTE FUNCTION ferrex.clear_collection_exports();

-- The owner preview and the reader use this exact projection. Positions
-- here never appear on the wire. Only relative order inside one library
-- survives. Legacy playlist grants and imported M3U retain their IDs.
CREATE FUNCTION ferrex.collection_audio_members(subject uuid,shelf uuid)
RETURNS TABLE(member uuid,item uuid,position_key numeric,track bigint,duration_ms bigint)
LANGUAGE sql STABLE ROWS 250 AS $$
    SELECT e.id,x.item,e.position_key,x.track,a.duration_ms::bigint
    FROM ferrex.collection_occurrences e
    JOIN ferrex.catalog_entries r ON r.library_id=e.library_id AND r.id=e.target_id AND r.available
    JOIN LATERAL (
        SELECT r.id AS item,0::bigint AS track WHERE r.kind='music.recording'
        UNION ALL
        SELECT o.child_id,o.position::bigint
        FROM ferrex.catalog_play_order o
        WHERE o.library_id=shelf AND o.parent_id=e.target_id
          AND o.scheme=CASE r.kind WHEN 'music.release' THEN 'album' WHEN 'music.artist' THEN 'songs' END
    ) x ON true
    JOIN ferrex.catalog_music_audio a ON a.library_id=shelf AND a.id=x.item
    WHERE e.collection_id=subject AND e.library_id=shelf AND e.kind='catalog'
    ORDER BY e.position_key,e.id,x.track,x.item
    LIMIT 32769
$$;

CREATE FUNCTION ferrex.public_audio_collections(viewer uuid,shelf uuid)
RETURNS TABLE(id uuid,title text,revision bigint,created_at timestamptz,updated_at timestamptz)
LANGUAGE sql STABLE AS $$
    SELECT c.id,c.title,c.revision,c.created_at,c.updated_at
      FROM ferrex.collection_definitions c
      JOIN ferrex.collection_listening p ON p.collection_id=c.id
      JOIN ferrex.libraries l ON l.id=shelf AND l.enabled AND l.library_type='music'
         AND l.private_owner_id IS NULL
     WHERE c.owner_type='user' AND c.visibility='public' AND c.deleted_at IS NULL
       AND c.archived_at IS NULL AND c.kind='manual' AND c.source='manual'
       AND c.definition_engine='legacy' AND shelf=ANY(p.libraries)
       AND (c.library_id IS NULL OR c.library_id=shelf)
       AND ferrex.content_account_can_read_library(c.owner_user_id,shelf)
       AND ferrex.content_account_can_read_library(viewer,shelf)
       AND ferrex.collection_visible_to(c,viewer)
       AND NOT EXISTS(SELECT FROM ferrex.catalog_playlists old WHERE old.id=c.id)
$$;

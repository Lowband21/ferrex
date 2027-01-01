-- The evaluated sequence belongs to a library-scoped dynamic Collection.
-- The Home attachment controls placement only. Repeated placement requests
-- resolve to the same live Collection even if the previous response was lost.
ALTER TABLE ferrex.collection_definitions
    DROP CONSTRAINT collection_definitions_definition_engine_check,
    ADD CONSTRAINT collection_definitions_definition_engine_check CHECK (
        definition_engine IN ('legacy','browse_query_v1','music_added_v1','music_released_v1')
    ),
    ADD CONSTRAINT collection_album_scope CHECK (
        definition_engine NOT IN ('music_added_v1','music_released_v1')
        OR (owner_type='user' AND owner_user_id IS NOT NULL AND scope='library'
            AND library_id IS NOT NULL AND kind='dynamic_rule')
    );

CREATE UNIQUE INDEX collection_album_source
    ON ferrex.collection_definitions (owner_user_id, library_id, definition_engine)
    WHERE definition_engine IN ('music_added_v1','music_released_v1')
        AND deleted_at IS NULL AND archived_at IS NULL;
CREATE INDEX catalog_recent_albums
    ON ferrex.catalog_items (library_id, created_at DESC, id)
    WHERE kind='music.release';

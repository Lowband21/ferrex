-- Shared collections use an unqualified typed UUID. Keep a reverse link
-- with a real foreign key, including for two libraries with the same item ID.
-- No duplicate title, media path, order, watch state or synthetic provider ID.
CREATE TABLE ferrex.catalog_video_keys (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    id uuid NOT NULL UNIQUE DEFAULT uuidv7(),
    PRIMARY KEY (library_id,item_id),
    FOREIGN KEY (library_id,item_id)
        REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE FUNCTION ferrex.catalog_assign_video_key() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO ferrex.catalog_video_keys(library_id,item_id) VALUES (NEW.library_id,NEW.id)
    ON CONFLICT (library_id,item_id) DO NOTHING;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_assign_video_key AFTER INSERT OR UPDATE OF kind,family ON ferrex.catalog_items
    FOR EACH ROW WHEN (NEW.family='mixed_video' AND NEW.kind IN ('film.movie','tv.series','tv.season','tv.episode'))
    EXECUTE FUNCTION ferrex.catalog_assign_video_key();
INSERT INTO ferrex.catalog_video_keys(library_id,item_id)
    SELECT library_id,id FROM ferrex.catalog_items
     WHERE family='mixed_video' AND kind IN ('film.movie','tv.series','tv.season','tv.episode');

-- This is a compatibility surface switch for collection reads. It grants
-- no authority. Each caller still checks the current viewer and library.
CREATE VIEW ferrex.catalog_collection_media AS
SELECT r.library_id,r.item_id,r.id,split_part(i.kind,'.',2) AS kind,
       (l.enabled AND current_setting('ferrex.catalog_anime',true)='on') IS TRUE AS enabled
  FROM ferrex.catalog_video_keys r
  JOIN ferrex.catalog_items i ON i.library_id=r.library_id AND i.id=r.item_id
  JOIN ferrex.libraries l ON l.id=r.library_id AND l.library_type='mixed_video'
 WHERE i.family='mixed_video' AND i.kind IN ('film.movie','tv.series','tv.season','tv.episode');

-- Keep the mapping even while disabled. A hidden member must never take the
-- "deleted item" recovery path for unrestricted collection owners.
CREATE OR REPLACE VIEW ferrex.content_media_libraries AS
    SELECT 'movie'::text AS kind,id,library_id FROM ferrex.movie_references
    UNION ALL SELECT 'series'::text,id,library_id FROM ferrex.series
    UNION ALL SELECT 'season'::text,se.id,s.library_id FROM ferrex.season_references se JOIN ferrex.series s ON s.id=se.series_id AND s.library_id=se.library_id
    UNION ALL SELECT 'episode'::text,e.id,s.library_id FROM ferrex.episode_references e JOIN ferrex.series s ON s.id=e.series_id
    UNION ALL SELECT kind,id,CASE WHEN enabled THEN library_id END FROM ferrex.catalog_collection_media;

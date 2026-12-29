-- One normalized picture per library and input fingerprint. The original
-- slot, provenance, pin and authorization remain specific to each item.
CREATE TABLE ferrex.catalog_pictures (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    fingerprint text NOT NULL,
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) BETWEEN 1 AND 8388608),
    PRIMARY KEY(library_id,fingerprint)
);
ALTER TABLE ferrex.catalog_artwork
    ALTER COLUMN jpeg DROP NOT NULL,
    ADD COLUMN picture text,
    ADD CONSTRAINT catalog_cover_content CHECK (
        (jpeg IS NOT NULL AND picture IS NULL)
        OR (jpeg IS NULL AND picture IS NOT NULL AND picture=fingerprint)),
    ADD FOREIGN KEY (library_id,picture) REFERENCES ferrex.catalog_pictures(library_id,fingerprint)
        DEFERRABLE INITIALLY DEFERRED;

CREATE INDEX catalog_pictures_by_slot ON ferrex.catalog_artwork(library_id,picture)
    WHERE picture IS NOT NULL;

CREATE FUNCTION ferrex.catalog_release_picture() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND OLD.picture IS NOT DISTINCT FROM NEW.picture THEN RETURN NULL; END IF;
    DELETE FROM ferrex.catalog_pictures
      WHERE library_id=OLD.library_id AND fingerprint=OLD.picture
        AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                         WHERE a.library_id=OLD.library_id AND a.picture=OLD.picture);
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_picture_unused AFTER DELETE OR UPDATE OF picture ON ferrex.catalog_artwork
    FOR EACH ROW WHEN (OLD.picture IS NOT NULL) EXECUTE FUNCTION ferrex.catalog_release_picture();

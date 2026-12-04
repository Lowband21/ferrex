-- When a scan finds a media file missing, it records the time instead of
-- tombstoning the file at once. The file stays in the catalog for a grace
-- period, so an upgrade that deletes the old file before its replacement is
-- written does not remove the title. The scanner tombstones the file once the
-- grace period has passed and the file is still gone.
ALTER TABLE ferrex.media_files ADD COLUMN missing_since timestamp with time zone;

CREATE INDEX idx_media_files_missing_since
    ON ferrex.media_files (missing_since)
    WHERE missing_since IS NOT NULL AND is_available;

-- Old scanners stamped the file after storing only the first episode of a
-- range. Revisit those files without deleting their existing episode IDs.
WITH legacy_ranges AS (
    UPDATE ferrex.media_files f
    SET fingerprint_mtime_ms = NULL, fingerprint_weak_hash = NULL
    WHERE f.media_type = 'episode'
      AND f.is_available
      AND regexp_replace(f.file_path, '^.*/', '') ~*
          '(^|[^a-z0-9])(s[0-9]{1,3}e[0-9]{1,3}([ _]*-[ _]*(e|s[0-9]{1,3}e)?|e)|[0-9]{1,2}x[0-9]{1,3}[ _]*-[ _]*x?)[0-9]{1,3}((e[0-9]{1,3})*[^a-z0-9]|(e[0-9]{1,3})*$)'
      AND (SELECT count(*) FROM ferrex.episode_references e WHERE e.file_id = f.id) = 1
    RETURNING library_id, regexp_replace(file_path, '/[^/]*$', '') AS folder
)
UPDATE ferrex.scan_cursors c
SET listing_hash = '', last_scan_at = LEAST(c.last_scan_at, NOW() - INTERVAL '1 day')
FROM legacy_ranges r
WHERE c.library_id = r.library_id AND c.folder_path_norm = r.folder;

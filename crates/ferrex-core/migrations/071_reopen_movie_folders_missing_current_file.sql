-- A movie whose current file was tombstoned left the catalog. When its folder
-- already holds a replacement that could not be identified by name (a quality
-- upgrade in a folder whose name TMDB search does not match), the folder's
-- listing no longer changes, so it was never scanned again. Reopen those
-- folders: the next scan lets the replacement keep the folder's movie.
UPDATE ferrex.scan_cursors AS c
SET listing_hash = '',
    last_scan_at = LEAST(c.last_scan_at, NOW() - INTERVAL '30 days')
FROM ferrex.movie_references AS mr
JOIN ferrex.media_files AS mf
  ON mf.id = mr.file_id
 AND mf.library_id = mr.library_id
WHERE NOT mf.is_available
  AND c.library_id = mf.library_id
  AND c.folder_path_norm = regexp_replace(mf.file_path, '/[^/]*$', '');

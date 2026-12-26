-- Compare the complete vector. Concurrent transactions can allocate source
-- revisions out of commit order, so a maximum is not a publication fence.
WITH scope AS MATERIALIZED (
    SELECT id, library_type FROM libraries
    WHERE id=ANY($1::uuid[]) AND enabled AND library_type IN ('movies','tvshows')
)
SELECT ARRAY(SELECT id FROM scope ORDER BY id) AS "libraries!",
       ARRAY(SELECT library_type::text FROM scope ORDER BY id) AS "kinds!",
       ARRAY(SELECT p.source_revision FROM archive_publications p
             JOIN scope s ON s.id=p.library_id
             ORDER BY p.library_id,p.kind,p.archive_key) AS "revisions!",
       -- A file can contain several episodes. Changes to the additional
       -- memberships do not touch the ordinary archive publication.
       ARRAY(SELECT e.id FROM episode_file_memberships m
             JOIN episode_references e ON e.id=m.episode_id AND e.file_id=m.file_id
             JOIN series t ON e.series_id=t.id JOIN scope s ON s.id=t.library_id
             JOIN media_files f ON f.library_id=s.id AND f.id=m.file_id
             WHERE f.media_id<>e.id ORDER BY e.id) AS "additional!",
       ARRAY(SELECT DISTINCT e.id FROM episode_file_memberships m
             JOIN episode_references e ON e.id=m.episode_id AND e.file_id<>m.file_id
             JOIN series t ON e.series_id=t.id JOIN scope s ON s.id=t.library_id
             JOIN media_files f ON f.library_id=s.id AND f.id=m.file_id
             WHERE f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
             ORDER BY e.id) AS "alternates!"

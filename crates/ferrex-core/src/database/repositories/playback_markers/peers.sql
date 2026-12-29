-- Count an episode at most once. Do not let a different filename for
-- the current source supply a witness. Each cut is verified independently.
WITH target AS (
    SELECT id, fingerprint_device_id AS device, fingerprint_inode AS inode
    FROM media_files WHERE id=$1
), physical AS (
    SELECT f.file_id, f.episode,
           row_number() OVER (PARTITION BY m.fingerprint_device_id,
               coalesce(m.fingerprint_inode::text, f.file_id::text)
               ORDER BY abs(f.episode::int-$5::smallint),f.episode,f.file_id) AS physical_rank
    FROM playback_marker_features f
    JOIN playback_marker_sources s USING (file_id, library_id, series_id, season, episode)
    JOIN media_files m ON m.id=f.file_id
    JOIN playback_markers p ON p.file_id=f.file_id AND NOT p.stale
        AND p.source_stamp=f.source_stamp AND p.media_id=s.media_id
    CROSS JOIN target t
    WHERE f.library_id=$2 AND f.series_id=$3 AND f.season=$4
      AND f.episode<>$5 AND f.episode>0 AND f.file_id<>t.id
      AND NOT coalesce(m.fingerprint_inode=t.inode AND m.fingerprint_device_id=t.device,false)
), candidates AS (
    SELECT DISTINCT ON (episode) file_id, episode FROM physical
    WHERE physical_rank=1 ORDER BY episode,file_id
), nearest AS (
    SELECT file_id FROM candidates
    ORDER BY abs(episode::int-$5), episode, file_id LIMIT 7
)
SELECT f.opening AS "opening?", f.ending AS "ending?"
FROM nearest n JOIN playback_marker_features f USING (file_id)
ORDER BY abs(f.episode::int-$5), f.episode, f.file_id

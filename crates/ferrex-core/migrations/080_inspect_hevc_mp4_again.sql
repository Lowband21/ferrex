-- Inspection now notes what an MP4 file calls its video, which decides whether
-- Apple's player shows a picture. It only matters for HEVC, so only those
-- files are read again.
DELETE FROM ferrex.media_inspections
WHERE facts ->> 'container' = 'mp4'
  AND facts -> 'video' @> '[{"codec": "hevc"}]';

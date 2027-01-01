-- Some files claim a Dolby Vision that no picture of them has. Keep what is
-- known usable while the background inspector looks at the first picture.
UPDATE ferrex.media_inspections
SET complete = false
WHERE complete
  AND facts -> 'video' @> '[{"codec": "hevc", "dolby_vision": {}}]';

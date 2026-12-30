-- Keep existing inspection data usable while the background inspector
-- checks alternative mixes. Single-track files need no further work.
UPDATE ferrex.media_inspections
SET complete = false
WHERE complete
  AND facts ->> 'container' IN ('matroska', 'mp4')
  AND facts -> 'duration' >= '60'::jsonb
  AND facts -> 'audio' @> '[{"default": true}]'
  AND EXISTS (
      SELECT FROM jsonb_array_elements(facts -> 'audio') AS track
      WHERE track ? 'language'
        AND NOT track @> '{"commentary": true}'
        AND NOT track @> '{"visual_impaired": true}'
      HAVING bool_or(track @> '{"default": true}')
         AND bool_or(track ->> 'channels' IN ('1', '2'))
         AND bool_or(track ->> 'channels' NOT IN ('1', '2'))
  );

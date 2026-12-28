-- Select a track only from lines inside a played interval. In particular
-- a newly added line in an unseen episode cannot win a language tie.
WITH eligible AS (
    SELECT x.ord, x.file, t.id AS source, t.extracted_at, t.language_code,
           g.cue_index, g.id AS segment, octet_length(g.cue_text) AS bytes
    FROM unnest($1::uuid[], $2::bigint[], $3::bigint[], $9::bigint[])
        WITH ORDINALITY AS x(file, lo, hi, changed_ms, ord)
    JOIN transcript_sources t ON t.media_file_id = x.file AND t.status = 'active'
    JOIN media_files f ON f.id = t.media_file_id AND f.library_id = t.library_id
        AND f.media_id = t.media_id AND f.media_type = t.media_type
    JOIN transcript_segments g ON g.transcript_source_id = t.id
        AND g.start_ms >= x.lo AND g.end_ms <= x.hi
    WHERE f.library_id = $4 AND f.is_available AND f.tombstoned_at IS NULL
      AND ferrex.content_account_can_read_library($5, f.library_id)
      AND t.purged_at IS NULL AND t.invalidated_at IS NULL AND t.extracted_at IS NOT NULL
      -- A newly watched replacement may still have the old index on disk.
      AND extract(epoch FROM t.extracted_at) * 1000 >= x.changed_ms
      AND g.status = 'active' AND g.invalidated_at IS NULL AND g.purged_at IS NULL
      AND octet_length(g.cue_text) <= 4096
), chosen AS (
    SELECT DISTINCT ON (file) file, source
    FROM eligible
    ORDER BY file, (lower(language_code) = lower($6)) DESC,
             (split_part(lower(language_code), '-', 1)
              IN (lower($10), lower($11))) DESC,
             language_code, source
), recent AS (
    SELECT e.ord, e.source, e.extracted_at, e.language_code, e.segment, e.cue_index, e.bytes
    FROM eligible e JOIN chosen c USING (file, source)
    ORDER BY e.ord DESC, e.cue_index DESC
    LIMIT $7
), bounded AS (
    SELECT ord, source, extracted_at, language_code, segment,
           sum(bytes) OVER (ORDER BY ord DESC, cue_index DESC) AS used
    FROM recent
)
-- Join the text payload only after bounding both cue count and bytes.
SELECT ord AS "ord!", source AS "source!", extracted_at AS "extracted_at!",
       g.start_ms AS "start_ms!", g.end_ms AS "end_ms!", g.cue_text AS "cue_text!",
       coalesce(bounded.language_code, 'und')::text AS "language!",
       -- Only the manual single-file replay needs this fact. A different
       -- track may have a line in a gap on the requested one. That makes
       -- only this moment unavailable.
       CASE WHEN $12::boolean AND $6 <> '' THEN EXISTS (
           SELECT FROM transcript_sources t
           WHERE t.library_id = $4 AND t.media_file_id = ($1::uuid[])[1]
             AND t.status = 'active' AND t.purged_at IS NULL AND t.invalidated_at IS NULL
             AND t.extracted_at IS NOT NULL
             AND extract(epoch FROM t.extracted_at) * 1000 >= ($9::bigint[])[1]
             AND (lower(t.language_code) = lower($6)
                  OR split_part(lower(t.language_code), '-', 1) IN (lower($10), lower($11)))
       ) ELSE false END AS "has_language!"
FROM bounded JOIN transcript_segments g ON g.id = bounded.segment
WHERE used <= $8
ORDER BY ord, g.start_ms, g.cue_index

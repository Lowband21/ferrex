SELECT NOT EXISTS (
    SELECT FROM unnest($1::uuid[], $2::timestamptz[]) AS x(source, seen_at)
    WHERE NOT EXISTS (
        SELECT FROM transcript_sources t
        WHERE t.id = x.source AND t.extracted_at = x.seen_at
          AND t.status = 'active' AND t.purged_at IS NULL
          AND t.invalidated_at IS NULL
    )
) AS "current!"

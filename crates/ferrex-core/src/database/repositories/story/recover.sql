-- Mark only the part at or after this entrance as unsafe. Playing a new
-- interval subtracts exactly that interval from the mask in record.sql.
-- An alternate edition of the same episode has no shared clock.
UPDATE story_coverage c
SET withheld = c.withheld + (c.played * int8multirange(
    int8range(CASE WHEN c.file_id = $3 THEN $4::bigint ELSE 0::bigint END, NULL, '[)')))
FROM media_files f
LEFT JOIN episode_references e ON f.media_type = 'episode' AND e.id = f.media_id
WHERE c.account_id = $1 AND c.generation = $2
  AND c.file_id = f.id AND f.library_id = $5
  AND (f.media_id = $6 OR (e.series_id = $7 AND $8::smallint > 0 AND $9::smallint > 0
       AND (e.season_number, e.episode_number) >= ($8, $9)))

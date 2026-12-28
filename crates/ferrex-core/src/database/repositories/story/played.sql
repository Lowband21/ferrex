-- Intersect all participants before taking a page or consulting dialogue.
-- One viewer is the ordinary case. A missing report grants no common time.
WITH people AS (
    SELECT * FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY
        AS p(account_id, generation, ord)
), common AS (
    SELECT f.id AS file_id, array_agg(c.revision ORDER BY p.ord) AS revisions,
           e.season_number, e.episode_number, range_intersect_agg(c.played - c.withheld) AS played
    FROM people p
    JOIN story_coverage c USING (account_id, generation)
    JOIN media_files f ON f.id = c.file_id AND f.library_id = $3
    LEFT JOIN episode_references e ON e.id = f.media_id AND f.media_type = 'episode'
        AND (e.file_id = f.id OR EXISTS (
            SELECT FROM episode_file_memberships x
            WHERE x.file_id = f.id AND x.episode_id = e.id))
    WHERE f.is_available AND f.tombstoned_at IS NULL
      AND (f.id = $4 OR (e.series_id = $6 AND
           (e.season_number, e.episode_number) < ($7, $8)))
    GROUP BY f.id, e.season_number, e.episode_number
    HAVING count(*) = cardinality($1)
)
SELECT c.file_id AS "file_id!", c.revisions AS "revisions!",
       lower(r.played) AS "start_ms!", upper(r.played) AS "end_ms!"
FROM common c
CROSS JOIN LATERAL unnest(CASE WHEN c.file_id = $4 THEN
    c.played * int8multirange(int8range(0::bigint, $5, '[)'))
    ELSE c.played END) AS r(played)
ORDER BY (c.file_id = $4) DESC, c.season_number DESC, c.episode_number DESC,
         c.file_id, lower(r.played) DESC
LIMIT $9

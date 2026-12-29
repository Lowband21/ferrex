-- Resolve direct Resume and Next Up for the entire authorized library set.
-- Activity includes completed episodes even if the file later disappeared.
-- An actual target must still be playable in that same library.
WITH targets AS (
    SELECT p.*,rank() OVER (PARTITION BY p.library_id ORDER BY p.last_watched DESC) AS ranking
    FROM ferrex.continue_episodes($1,$2,$3,$4,$5,$6) p
)
SELECT t.series_id AS "series_id!", t.library_id AS "library_id!",
       t.episode_id AS "episode_id!",
       t.is_resume AS "is_resume!", t.elapsed AS "position!", t.runtime AS "duration!",
       t.season_number AS "season_number!", t.episode_number AS "episode_number!",
       t.last_watched AS "last_watched!", coalesce(m.name,s.title) AS "title!",
       m.primary_poster_image_id AS "poster_iid?"
FROM targets t
JOIN series s ON s.id=t.series_id
LEFT JOIN series_metadata m ON m.series_id=s.id
-- Include ties at the boundary. Rust applies the same title and ID comparison
-- to library rows regardless of the database's locale.
WHERE t.ranking <= $7::bigint

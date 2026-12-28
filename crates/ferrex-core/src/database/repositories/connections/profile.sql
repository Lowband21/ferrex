-- The caller already resolved this identity in the authorized graph.
-- Never expose service identifiers or links from a person's contact fields.
SELECT tmdb_id AS id,
       left(known_for_department, 128) AS known_for_department,
       left(biography, 16384) AS biography,
       to_char(birthday, 'YYYY-MM-DD') AS birthday,
       to_char(deathday, 'YYYY-MM-DD') AS deathday,
       left(place_of_birth, 320) AS place_of_birth
  FROM persons
 WHERE tmdb_id = $1

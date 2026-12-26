SELECT generation FROM story_viewers
WHERE account_id = $1 AND generation = $2
FOR UPDATE

SELECT EXISTS (
    SELECT FROM story_edits WHERE account_id = $1 AND id = $2
) AS "active!"

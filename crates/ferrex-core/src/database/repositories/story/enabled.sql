SELECT EXISTS (
    SELECT FROM story_viewers WHERE account_id = $1
) AS "enabled!"

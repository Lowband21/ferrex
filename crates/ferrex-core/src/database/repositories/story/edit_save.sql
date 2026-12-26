INSERT INTO story_edits
    (account_id, generation, name, document, file_ids, revisions, duration_ms, has_links)
SELECT $1, $2, $3, $4, $5, $6, $7, $8
WHERE (SELECT count(*) FROM story_edits WHERE account_id = $1) < 32
RETURNING id

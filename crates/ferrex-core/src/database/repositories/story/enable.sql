INSERT INTO story_viewers (account_id)
SELECT id FROM users WHERE id = $1 AND is_active
ON CONFLICT (account_id) DO NOTHING

-- Match a completion to a linked title by its item, then by its file. One
-- condition over both cannot use a hash, so it derived the watch key of
-- every title again for each completed row.
CREATE OR REPLACE VIEW ferrex.completed_watch_titles AS
SELECT c.user_id,c.media_uuid,c.media_type,c.completed_at FROM ferrex.user_completed_media c
 WHERE NOT EXISTS(SELECT FROM ferrex.shared_watch_titles g
                   WHERE g.owner_id=c.user_id AND g.media_uuid=c.media_uuid)
   AND NOT EXISTS(SELECT FROM ferrex.shared_watch_titles g
                   WHERE g.owner_id=c.user_id AND g.file_id=c.media_uuid)
UNION ALL
SELECT g.owner_id,g.media_uuid,g.media_type,g.completed_at FROM ferrex.shared_watch_titles g WHERE g.is_watched;

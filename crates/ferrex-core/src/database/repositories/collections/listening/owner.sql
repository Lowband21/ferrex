SELECT c.title,c.revision,c.visibility,c.library_id,
       coalesce(p.record_listens,true) AS "history!",
       coalesce(p.libraries,'{}') AS "enabled!",
       p.last_change AS "change?",p.last_digest AS "digest?",
       (SELECT count(*) FROM ferrex.ordered_collection_entries e WHERE e.collection_id=c.id) AS "entries!"
  FROM ferrex.collection_definitions c
  LEFT JOIN ferrex.collection_listening p ON p.collection_id=c.id
 WHERE c.id=$1 AND c.owner_user_id=$2 AND c.owner_type='user' AND c.deleted_at IS NULL
   AND c.archived_at IS NULL AND c.kind='manual' AND c.source='manual' AND c.definition_engine='legacy'
   AND c.visibility<>'system'
   AND NOT EXISTS(SELECT FROM ferrex.catalog_playlists old WHERE old.id=c.id)
 FOR UPDATE OF c

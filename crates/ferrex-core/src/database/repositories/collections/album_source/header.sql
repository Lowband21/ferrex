SELECT d.library_id AS "library!",d.title,d.revision,d.definition_engine
  FROM ferrex.collection_definitions d
  JOIN ferrex.libraries l ON l.id=d.library_id AND l.enabled
       AND l.private_owner_id IS NULL AND l.library_type='music'
 WHERE d.id=$1 AND d.definition_engine IN ('music_added_v1','music_released_v1')
   AND d.deleted_at IS NULL AND d.archived_at IS NULL
   AND ferrex.collection_visible_to(d,$2) AND ferrex.content_account_can_read_library($2,l.id)
 FOR SHARE OF d

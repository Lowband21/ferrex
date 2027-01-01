-- Serialize new definitions within the library. Existing definitions keep
-- their own name, sharing policy and attachment state.
SELECT d.id AS "id?", d.title AS "title?", d.revision AS "revision?"
  FROM ferrex.libraries l
  LEFT JOIN ferrex.collection_definitions d
    ON d.library_id=l.id AND d.owner_user_id=$2 AND d.definition_engine=$3
   AND d.deleted_at IS NULL AND d.archived_at IS NULL
 WHERE l.id=$1 AND l.enabled AND l.library_type='music' AND l.private_owner_id IS NULL
 FOR NO KEY UPDATE OF l

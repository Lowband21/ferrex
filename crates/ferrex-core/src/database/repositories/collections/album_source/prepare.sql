UPDATE ferrex.collection_definitions
   SET definition_engine=$2,revision=1,etag=concat('collection:',id::text,':v1')
 WHERE id=$1 AND definition_engine='legacy' AND kind='dynamic_rule'

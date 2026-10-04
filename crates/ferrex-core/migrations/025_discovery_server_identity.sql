-- Bind durable discovery reservations and proposals to this server identity.
ALTER TABLE semantic_discovery_runs ADD COLUMN server_id uuid;
UPDATE semantic_discovery_runs r SET server_id=s.server_id FROM content_access_server s WHERE s.singleton=true;
ALTER TABLE semantic_discovery_runs ALTER COLUMN server_id SET NOT NULL;
UPDATE semantic_discovery_runs SET proposal=jsonb_set(proposal,'{server_id}',to_jsonb(server_id),true) WHERE proposal IS NOT NULL;

-- Root reservation054. Facts only; never rebind original execution authority.
SET search_path TO ferrex, public;
ALTER TABLE companion_connected_operations
    ADD COLUMN endpoint_identity_version smallint,
    ADD COLUMN origin_server_id uuid,
    ADD COLUMN controller_device_session_id uuid,
    ADD COLUMN controller_client_device_id uuid,
    ADD COLUMN receiver_device_session_id uuid,
    ADD COLUMN receiver_client_device_id uuid,
    ADD CONSTRAINT connected_endpoint_identity_complete CHECK (
        (endpoint_identity_version IS NULL AND origin_server_id IS NULL
         AND controller_device_session_id IS NULL AND controller_client_device_id IS NULL
         AND receiver_device_session_id IS NULL AND receiver_client_device_id IS NULL)
        OR (endpoint_identity_version IS NOT NULL AND endpoint_identity_version = 1 AND origin_server_id IS NOT NULL
         AND controller_device_session_id IS NOT NULL AND controller_client_device_id IS NOT NULL
         AND receiver_device_session_id IS NOT NULL AND receiver_client_device_id IS NOT NULL));

-- No FK to mutable/cascading endpoint rows: the captured IDs are historical facts.
-- Legacy NULL identities deliberately cannot be filled from newer authority.
CREATE FUNCTION connected_operation_identity_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.owner_id,NEW.id,NEW.controller_session_id,NEW.receiver_session_id,
           NEW.incarnation,NEW.grant_id,NEW.request,NEW.digest,
           NEW.endpoint_identity_version,NEW.origin_server_id,
           NEW.controller_device_session_id,NEW.controller_client_device_id,
           NEW.receiver_device_session_id,NEW.receiver_client_device_id)
       IS DISTINCT FROM
       ROW(OLD.owner_id,OLD.id,OLD.controller_session_id,OLD.receiver_session_id,
           OLD.incarnation,OLD.grant_id,OLD.request,OLD.digest,
           OLD.endpoint_identity_version,OLD.origin_server_id,
           OLD.controller_device_session_id,OLD.controller_client_device_id,
           OLD.receiver_device_session_id,OLD.receiver_client_device_id) THEN
        RAISE EXCEPTION 'connected_operation_identity_immutable';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER connected_operation_identity_immutable
    BEFORE UPDATE ON companion_connected_operations
    FOR EACH ROW EXECUTE FUNCTION connected_operation_identity_immutable();

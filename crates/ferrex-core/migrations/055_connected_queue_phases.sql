-- Root reservation055. Requires domain053;054 remains identity-only.
SET search_path TO ferrex, public;
-- A native EOF boundary is its own durable operation, not another execution of
-- an enqueue receipt. Its authority is the current registered receiver and
-- server queue; it must not invent/reuse a phone grant to advance local playback.
ALTER TABLE companion_connected_operations
    ADD COLUMN kind text NOT NULL DEFAULT 'command'
        CHECK(kind IN ('command','queue_boundary','transfer')),
    ALTER COLUMN grant_id DROP NOT NULL,
    ADD CONSTRAINT connected_operation_authority_kind CHECK(
        (kind='queue_boundary' AND grant_id IS NULL)
        OR (kind IN ('command','transfer') AND grant_id IS NOT NULL));
CREATE FUNCTION companion_connected_operation_kind_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.kind IS DISTINCT FROM OLD.kind THEN
        RAISE EXCEPTION 'connected operation kind is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER companion_connected_operation_kind_immutable BEFORE UPDATE ON companion_connected_operations
    FOR EACH ROW EXECUTE FUNCTION companion_connected_operation_kind_immutable();
CREATE TABLE companion_connected_queues (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    incarnation uuid NOT NULL,
    version smallint NOT NULL DEFAULT 1 CHECK(version=1),
    revision bigint NOT NULL CHECK(revision>0),
    document jsonb NOT NULL CHECK(jsonb_typeof(document)='object'),
    continuation_token_id uuid,
    active_operation_id uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,incarnation),
    FOREIGN KEY(owner_id,continuation_token_id) REFERENCES playback_continuations(owner_id,token_id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,active_operation_id) REFERENCES companion_connected_operations(owner_id,id)
        DEFERRABLE INITIALLY DEFERRED,
    CHECK(document->'entries' IS NOT NULL AND jsonb_typeof(document->'entries')='array' AND jsonb_array_length(document->'entries')<=64),
    CHECK(document->>'revision' IS NOT NULL AND (document->>'revision')::bigint=revision),
    CHECK((document#>>'{continuation,token_id}') IS NOT DISTINCT FROM continuation_token_id::text),
    CHECK((document#>>'{boundary,request,operation_id}') IS NOT DISTINCT FROM active_operation_id::text)
);
-- No FK to expiring/cascading receiver/auth rows: retired queue facts survive.
CREATE INDEX companion_connected_queue_token ON companion_connected_queues(owner_id,continuation_token_id)
    WHERE continuation_token_id IS NOT NULL;

CREATE TABLE companion_connected_domain_attempts (
    owner_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    phase text NOT NULL CHECK(phase IN ('observe','finish','suspend','start','resume','transfer')),
    version smallint NOT NULL DEFAULT 1 CHECK(version=1),
    domain_command_id uuid NOT NULL,
    request jsonb NOT NULL CHECK(jsonb_typeof(request)='object'),
    input_token_id uuid,
    origin_operation_id uuid,
    first_fact jsonb CHECK(first_fact IS NULL OR jsonb_typeof(first_fact)='object'),
    receipt_command_id uuid,
    output_token_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,operation_id,phase),
    UNIQUE(owner_id,domain_command_id),
    FOREIGN KEY(owner_id,operation_id) REFERENCES companion_connected_operations(owner_id,id)
        ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,origin_operation_id) REFERENCES companion_connected_operations(owner_id,id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,receipt_command_id) REFERENCES watch_command_receipts(owner_id,command_id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,input_token_id) REFERENCES playback_continuations(owner_id,token_id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,output_token_id) REFERENCES playback_continuations(owner_id,token_id)
        DEFERRABLE INITIALLY DEFERRED,
    CHECK((first_fact IS NULL AND receipt_command_id IS NULL AND output_token_id IS NULL)
       OR (first_fact IS NOT NULL AND receipt_command_id IS NOT NULL AND receipt_command_id=domain_command_id))
);
CREATE INDEX companion_connected_phase_input_token ON companion_connected_domain_attempts(owner_id,input_token_id)
    WHERE input_token_id IS NOT NULL;
CREATE INDEX companion_connected_phase_output_token ON companion_connected_domain_attempts(owner_id,output_token_id)
    WHERE output_token_id IS NOT NULL;

-- Canonical reference query for Services and domain cleanup. Token/receipt FKs
-- also prevent deleting evidence while a queue or immutable phase refers to it.
CREATE FUNCTION companion_connected_operation_in_queue(who uuid, operation uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS(SELECT 1 FROM companion_connected_queues q WHERE q.owner_id=who
        AND (q.active_operation_id=operation OR EXISTS(
            SELECT 1 FROM jsonb_array_elements(q.document->'entries') e
            WHERE e->>'operation_id'=operation::text)))
$$;
CREATE FUNCTION companion_connected_token_referenced(who uuid, token uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS(SELECT 1 FROM companion_connected_queues q
        WHERE q.owner_id=who AND q.continuation_token_id=token)
      OR EXISTS(SELECT 1 FROM companion_connected_domain_attempts a
        WHERE a.owner_id=who AND (a.input_token_id=token OR a.output_token_id=token))
$$;
CREATE FUNCTION companion_connected_receipt_referenced(who uuid, command uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS(SELECT 1 FROM companion_connected_domain_attempts a
        WHERE a.owner_id=who AND a.receipt_command_id=command)
      OR EXISTS(SELECT 1 FROM playback_continuations t WHERE t.owner_id=who
        AND (t.created_command_id=command OR t.consumed_command_id=command)
        AND (t.consumed_at IS NULL OR companion_connected_token_referenced(who,t.token_id)))
$$;

CREATE FUNCTION companion_connected_token_live(who uuid, token uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    WITH RECURSIVE live(token_id) AS (
        (SELECT t.token_id FROM playback_continuations t WHERE t.owner_id=who AND t.consumed_at IS NULL
         UNION SELECT q.continuation_token_id FROM companion_connected_queues q
            WHERE q.owner_id=who AND q.continuation_token_id IS NOT NULL
         UNION SELECT ids.token_id FROM companion_connected_domain_attempts a
            JOIN companion_connected_operations o ON o.owner_id=a.owner_id AND o.id=a.operation_id
            CROSS JOIN LATERAL (VALUES(a.input_token_id),(a.output_token_id)) AS ids(token_id)
            WHERE a.owner_id=who AND ids.token_id IS NOT NULL
              AND (a.first_fact IS NULL OR o.execution IN ('pending','authorized','unknown')
                OR companion_connected_operation_in_queue(who,a.operation_id)))
        UNION SELECT a.input_token_id FROM companion_connected_domain_attempts a
            JOIN live l ON l.token_id=a.output_token_id
            WHERE a.owner_id=who AND a.input_token_id IS NOT NULL
    )
    SELECT EXISTS(SELECT 1 FROM live WHERE token_id=token)
$$;

CREATE FUNCTION companion_connected_queue_references_valid() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE queue_document jsonb;
BEGIN
    -- Stable entry submission IDs are pins even though entries live in the
    -- bounded typed document. Missing records never become a reconstructed queue.
    -- Deferred triggers may have several historical NEW versions; inspect the
    -- current queue so an atomic dequeue+eligible prune is not falsely refused.
    SELECT document INTO queue_document FROM companion_connected_queues
        WHERE owner_id=NEW.owner_id AND incarnation=NEW.incarnation;
    IF queue_document IS NULL THEN RETURN NEW; END IF;
    IF EXISTS(SELECT 1 FROM jsonb_array_elements(queue_document->'entries') e
        WHERE NOT EXISTS(SELECT 1 FROM companion_connected_operations o
            WHERE o.owner_id=NEW.owner_id AND o.id::text=e->>'operation_id')) THEN
        RAISE EXCEPTION 'connected queue submission evidence unavailable';
    END IF;
    RETURN NEW;
END $$;
CREATE CONSTRAINT TRIGGER companion_connected_queue_references_valid
    AFTER INSERT OR UPDATE ON companion_connected_queues
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
    EXECUTE FUNCTION companion_connected_queue_references_valid();

CREATE FUNCTION companion_connected_phase_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        IF NOT EXISTS(SELECT 1 FROM users WHERE id=OLD.owner_id) THEN RETURN OLD; END IF;
        IF OLD.first_fact IS NULL OR EXISTS(
            SELECT 1 FROM companion_connected_domain_attempts a
            WHERE a.owner_id=OLD.owner_id AND a.operation_id=OLD.operation_id AND a.first_fact IS NULL)
          OR EXISTS(
            SELECT 1 FROM companion_connected_operations o
            WHERE o.owner_id=OLD.owner_id AND o.id=OLD.operation_id
              AND (o.execution IN ('pending','authorized','unknown') OR o.retained_until>=clock_timestamp()))
          OR companion_connected_operation_in_queue(OLD.owner_id,OLD.operation_id)
          OR companion_connected_token_live(OLD.owner_id,OLD.input_token_id)
          OR companion_connected_token_live(OLD.owner_id,OLD.output_token_id) THEN
            RAISE EXCEPTION 'connected phase evidence is retained';
        END IF;
        RETURN OLD;
    END IF;
    IF ROW(NEW.owner_id,NEW.operation_id,NEW.phase,NEW.version,NEW.domain_command_id,
           NEW.request,NEW.input_token_id,NEW.origin_operation_id,NEW.created_at)
       IS DISTINCT FROM ROW(OLD.owner_id,OLD.operation_id,OLD.phase,OLD.version,OLD.domain_command_id,
           OLD.request,OLD.input_token_id,OLD.origin_operation_id,OLD.created_at)
       OR OLD.first_fact IS NOT NULL THEN
        RAISE EXCEPTION 'connected phase identity and first fact are immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER companion_connected_phase_immutable BEFORE UPDATE OR DELETE ON companion_connected_domain_attempts
    FOR EACH ROW EXECUTE FUNCTION companion_connected_phase_immutable();

CREATE FUNCTION companion_connected_operation_retained() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS(SELECT 1 FROM users WHERE id=OLD.owner_id) AND (
        OLD.execution IN ('pending','authorized','unknown')
        OR companion_connected_operation_in_queue(OLD.owner_id,OLD.id)
        OR EXISTS(SELECT 1 FROM companion_connected_domain_attempts a
            WHERE a.owner_id=OLD.owner_id AND (a.operation_id=OLD.id OR a.origin_operation_id=OLD.id))) THEN
        RAISE EXCEPTION 'connected operation evidence is retained';
    END IF;
    RETURN OLD;
END $$;
CREATE TRIGGER companion_connected_operation_retained BEFORE DELETE ON companion_connected_operations
    FOR EACH ROW EXECUTE FUNCTION companion_connected_operation_retained();

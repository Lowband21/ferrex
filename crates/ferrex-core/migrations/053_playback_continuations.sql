-- Domain-owned non-executable continuations. Services owns 052/054 and attempts.
DO $$
DECLARE app_schema text;
BEGIN
    SELECT n.nspname INTO app_schema FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE c.relname='watch_command_receipts' AND c.relkind IN ('r','p')
      AND n.nspname IN ('ferrex','public')
    ORDER BY CASE WHEN n.nspname='ferrex' THEN 0 ELSE 1 END LIMIT 1;
    IF app_schema IS NULL THEN RAISE EXCEPTION 'watch receipt schema unavailable'; END IF;
    PERFORM set_config('search_path',format('%I, public',app_schema),false);
END $$;

CREATE TABLE playback_continuations (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_id uuid NOT NULL,
    payload_version smallint NOT NULL DEFAULT 1 CHECK(payload_version=1),
    kind text NOT NULL CHECK(kind IN ('after_eof','open_item')),
    payload jsonb NOT NULL CHECK(jsonb_typeof(payload)='object'),
    created_command_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    consumed_command_id uuid,
    consumed_at timestamptz,
    PRIMARY KEY(owner_id,token_id),
    UNIQUE(owner_id,created_command_id),
    FOREIGN KEY(owner_id,created_command_id) REFERENCES watch_command_receipts(owner_id,command_id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(owner_id,consumed_command_id) REFERENCES watch_command_receipts(owner_id,command_id)
        DEFERRABLE INITIALLY DEFERRED,
    CHECK((consumed_command_id IS NULL)=(consumed_at IS NULL))
);

CREATE FUNCTION playback_continuation_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        -- Only account deletion may cascade. No cleanup of potentially retained
        -- active/unknown references or resurrection after forgetting consumption.
        IF EXISTS(SELECT 1 FROM users WHERE id=OLD.owner_id) THEN
            RAISE EXCEPTION 'continuation retention requires explicit domain retirement';
        END IF;
        RETURN OLD;
    END IF;
    IF ROW(NEW.owner_id,NEW.token_id,NEW.payload_version,NEW.kind,NEW.payload,NEW.created_command_id,NEW.created_at)
        IS DISTINCT FROM ROW(OLD.owner_id,OLD.token_id,OLD.payload_version,OLD.kind,OLD.payload,OLD.created_command_id,OLD.created_at)
        OR OLD.consumed_command_id IS NOT NULL
        OR NEW.consumed_command_id IS NULL OR NEW.consumed_at IS NULL THEN
        RAISE EXCEPTION 'continuation identity and consumption are immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER playback_continuation_immutable BEFORE UPDATE OR DELETE ON playback_continuations
    FOR EACH ROW EXECUTE FUNCTION playback_continuation_immutable();

CREATE FUNCTION playback_domain_receipt_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.request ? 'playback_domain' THEN
        IF TG_OP='UPDATE' OR EXISTS(SELECT 1 FROM users WHERE id=OLD.owner_id) THEN
            RAISE EXCEPTION 'immutable playback domain receipt is retained';
        END IF;
    END IF;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER playback_domain_receipt_immutable BEFORE UPDATE OR DELETE ON watch_command_receipts
    FOR EACH ROW EXECUTE FUNCTION playback_domain_receipt_immutable();

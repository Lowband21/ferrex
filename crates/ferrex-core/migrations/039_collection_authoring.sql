-- Query definitions remain owned by the original collection and its revision.
ALTER TABLE collection_definitions ADD COLUMN definition_engine text NOT NULL DEFAULT 'legacy'
    CHECK (definition_engine IN ('legacy','browse_query_v1'));
ALTER TABLE collection_definitions ADD CONSTRAINT collection_browse_kind
    CHECK (definition_engine='legacy' OR kind='dynamic_rule');
CREATE TABLE collection_browse_queries (
    collection_id uuid PRIMARY KEY REFERENCES collection_definitions(id) ON DELETE CASCADE,
    evaluator_version smallint NOT NULL CHECK (evaluator_version=1),
    query_json jsonb NOT NULL,
    query_hash text NOT NULL
);
-- Receipts outlive deletion of the result. They are never a recreation recipe.
CREATE TABLE collection_authoring_operations (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    server_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    payload_hash text NOT NULL,
    receipt jsonb NOT NULL,
    authority jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,server_id,operation_id)
);
CREATE FUNCTION collection_query_owner_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE engine text;
BEGIN
    SELECT definition_engine INTO engine FROM collection_definitions WHERE id=NEW.collection_id FOR UPDATE;
    IF (TG_TABLE_NAME='collection_browse_queries' AND engine IS DISTINCT FROM 'browse_query_v1')
       OR (TG_TABLE_NAME='collection_dynamic_rules' AND engine IS DISTINCT FROM 'legacy') THEN
        RAISE EXCEPTION 'collection query owner mismatch' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER collection_browse_owner BEFORE INSERT OR UPDATE ON collection_browse_queries
    FOR EACH ROW EXECUTE FUNCTION collection_query_owner_guard();
CREATE TRIGGER collection_legacy_rule_owner BEFORE INSERT OR UPDATE ON collection_dynamic_rules
    FOR EACH ROW EXECUTE FUNCTION collection_query_owner_guard();

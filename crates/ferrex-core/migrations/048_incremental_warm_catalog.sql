-- Refuse adoption while a prior worker/publication is alive. Application
-- startup holds these session locks across the entire pending migration chain.
DO $$BEGIN
    IF NOT pg_try_advisory_xact_lock(764835091234::bigint)
        OR NOT pg_try_advisory_xact_lock(764835091235::bigint) THEN
        RAISE EXCEPTION 'catalog_schema_worker_active' USING ERRCODE='55000';
    END IF;
END$$;

-- Old prepared SQL must fail before interpreting warm work as a private
-- generation, claiming dirty work, or reclaiming another worker's staging.
ALTER TABLE catalog_index_ready RENAME COLUMN generation TO storage_generation;
ALTER TABLE catalog_index_dirty RENAME COLUMN generation TO source_revision;
ALTER TABLE catalog_index_staging RENAME COLUMN generation TO work_token;
ALTER TABLE catalog_index_staging ADD COLUMN storage_generation bigint;
ALTER TABLE catalog_index_staging ADD COLUMN warm boolean NOT NULL DEFAULT false;
UPDATE catalog_index_staging SET storage_generation=work_token;
ALTER TABLE catalog_index_staging ALTER COLUMN storage_generation SET NOT NULL;
CREATE TABLE catalog_index_completion (
    library_id uuid PRIMARY KEY,
    work_token bigint NOT NULL,
    applied_revision bigint NOT NULL,
    storage_generation bigint
);
-- A lower bound, never the current sequence of a potentially dirty owner.
INSERT INTO catalog_index_completion SELECT library_id,storage_generation,storage_generation,storage_generation FROM catalog_index_ready;

CREATE OR REPLACE FUNCTION catalog_index_retry_new_generation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN NEW.retry_after := '-infinity'; RETURN NEW; END$$;

-- Keep the source-input classification and exact typed owner journal from047;
-- only the internal dirty-column protocol changes.
DO $$DECLARE definition text;
BEGIN
    SELECT pg_get_functiondef('catalog_index_invalidate()'::regprocedure) INTO definition;
    IF position('catalog_index_dirty(library_id,generation)' IN definition)=0
        OR position('SET generation=EXCLUDED.generation' IN definition)=0 THEN
        RAISE EXCEPTION 'catalog_invalidator_protocol_mismatch' USING ERRCODE='55000';
    END IF;
    definition := replace(definition,'catalog_index_dirty(library_id,generation)','catalog_index_dirty(library_id,source_revision)');
    definition := replace(definition,'SET generation=EXCLUDED.generation','SET source_revision=EXCLUDED.source_revision');
    EXECUTE definition;
END$$;

-- A committed warm batch is private because dirty remains present. These
-- constraints catch internal token mistakes; the worker lease serializes work.
ALTER TABLE catalog_index_staging ADD CONSTRAINT catalog_index_storage_mode
    CHECK(warm OR storage_generation=work_token);

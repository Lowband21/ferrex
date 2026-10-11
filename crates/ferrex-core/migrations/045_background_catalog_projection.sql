ALTER TABLE catalog_index_dirty ADD COLUMN last_attempted_at timestamptz NOT NULL DEFAULT '-infinity';
ALTER TABLE catalog_index_dirty ADD COLUMN retry_after timestamptz NOT NULL DEFAULT '-infinity';

-- New source generations do not inherit a previous failed attempt's delay.
CREATE FUNCTION catalog_index_retry_new_generation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.retry_after := '-infinity';
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_index_retry_new_generation BEFORE UPDATE OF generation ON catalog_index_dirty
FOR EACH ROW WHEN (OLD.generation IS DISTINCT FROM NEW.generation)
EXECUTE FUNCTION catalog_index_retry_new_generation();

-- Rich extraction belongs to background maintenance. Readers see only the
-- published generation; a dirty scope reports preparing, never stale/empty.
ALTER TABLE catalog_index_entries ADD COLUMN generation bigint NOT NULL DEFAULT 0;
ALTER TABLE catalog_index_entries DROP CONSTRAINT catalog_index_entries_pkey;
ALTER TABLE catalog_index_entries ADD PRIMARY KEY(kind,media_id,generation);
CREATE INDEX catalog_index_library_generation ON catalog_index_entries(library_id,generation);
CREATE TABLE catalog_index_ready (library_id uuid PRIMARY KEY, generation bigint NOT NULL);
-- Existing scalar rows are retained until the worker publishes fresh rows.
-- Mark every library dirty on migration so startup never accepts an old format.
WITH revision AS (UPDATE catalog_index_state SET sequence=sequence+1 RETURNING sequence)
INSERT INTO catalog_index_dirty SELECT l.id,r.sequence FROM libraries l CROSS JOIN revision r
ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation;

CREATE OR REPLACE FUNCTION catalog_index_prepare(scope uuid[]) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE revision bigint;
BEGIN
    IF EXISTS (
        SELECT 1 FROM unnest(scope) s(library_id)
        LEFT JOIN catalog_index_ready r USING(library_id)
        LEFT JOIN catalog_index_dirty d USING(library_id)
        WHERE r.library_id IS NULL OR d.library_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'catalog_index_preparing' USING ERRCODE='P0001';
    END IF;
    SELECT sequence INTO revision FROM catalog_index_state;
    RETURN revision;
END $$;

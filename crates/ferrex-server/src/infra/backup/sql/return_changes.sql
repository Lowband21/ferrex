-- Adds what was recorded since the backup. The restore itself is part of it.
-- An older backup has no table for that yet. Then the rows wait in a schema of
-- their own, which no backup has, for the update that makes the table.
DO $$
DECLARE
    shared text;
BEGIN
    IF to_regclass('ferrex_replaced.server_changes') IS NOT NULL THEN
        DROP SCHEMA IF EXISTS ferrex_kept CASCADE;
        CREATE SCHEMA ferrex_kept;
        CREATE TABLE ferrex_kept.server_changes AS
        SELECT * FROM ferrex_replaced.server_changes;
    END IF;
    IF to_regclass('ferrex_kept.server_changes') IS NULL THEN
        RETURN;
    END IF;
    -- Whoever joined since then has no account any more.
    UPDATE ferrex_kept.server_changes SET actor_id = NULL
    WHERE NOT EXISTS (SELECT FROM ferrex.users WHERE id = actor_id);
    IF to_regclass('ferrex.server_changes') IS NULL THEN
        RETURN;
    END IF;
    -- One of them can have columns that the other does not know yet.
    SELECT string_agg(quote_ident(a.attname), ', ') INTO shared
    FROM pg_attribute a
    JOIN pg_attribute b USING (attname)
    WHERE a.attrelid = 'ferrex.server_changes'::regclass
      AND b.attrelid = 'ferrex_kept.server_changes'::regclass
      AND a.attnum > 0 AND NOT a.attisdropped;
    EXECUTE format(
        'INSERT INTO ferrex.server_changes (%1$s)
         SELECT %1$s FROM ferrex_kept.server_changes ON CONFLICT DO NOTHING',
        shared
    );
    DROP SCHEMA ferrex_kept CASCADE;
END $$

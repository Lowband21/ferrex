-- Makes room for the rows of a backup, in any order: without foreign keys
-- and triggers, and without what the migrations put in themselves. Every step
-- counts at once, so that few locks are needed at a time.
DO $$
DECLARE
    one record;
BEGIN
    CREATE TEMPORARY TABLE restored_keys AS
    SELECT format('%I.%I', n.nspname, r.relname) AS place,
           quote_ident(c.conname) AS name,
           pg_get_constraintdef(c.oid) AS definition
    FROM pg_constraint c
    JOIN pg_class r ON r.oid = c.conrelid
    JOIN pg_namespace n ON n.oid = r.relnamespace
    WHERE c.contype = 'f' AND n.nspname = 'ferrex';

    CREATE TEMPORARY TABLE restored_tables AS
    SELECT format('%I.%I', n.nspname, r.relname) AS place
    FROM pg_class r
    JOIN pg_namespace n ON n.oid = r.relnamespace
    WHERE n.nspname = 'ferrex' AND r.relkind = 'r'
      AND r.relname NOT IN ('_sqlx_migrations', 'restoring');
    COMMIT;

    FOR one IN SELECT * FROM restored_keys LOOP
        EXECUTE format(
            'ALTER TABLE %s DROP CONSTRAINT %s', one.place, one.name
        );
        COMMIT;
    END LOOP;
    FOR one IN SELECT * FROM restored_tables LOOP
        EXECUTE format('ALTER TABLE %s DISABLE TRIGGER USER', one.place);
        EXECUTE 'TRUNCATE ' || one.place;
        COMMIT;
    END LOOP;
END $$

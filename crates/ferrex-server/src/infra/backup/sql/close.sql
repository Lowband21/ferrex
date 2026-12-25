-- Puts back what `open.sql` took away. A row whose foreign key points at
-- nothing makes this fail, and with it the whole restore.
DO $$
DECLARE
    one record;
BEGIN
    FOR one IN SELECT * FROM restored_keys LOOP
        EXECUTE format(
            'ALTER TABLE %s ADD CONSTRAINT %s %s',
            one.place, one.name, one.definition
        );
        COMMIT;
    END LOOP;
    FOR one IN SELECT * FROM restored_tables LOOP
        EXECUTE format('ALTER TABLE %s ENABLE TRIGGER USER', one.place);
        COMMIT;
    END LOOP;
    FOR one IN
        SELECT format('%I.%I', n.nspname, c.relname) AS name
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'ferrex' AND c.relkind = 'm'
        ORDER BY c.oid
    LOOP
        EXECUTE 'REFRESH MATERIALIZED VIEW ' || one.name;
        COMMIT;
    END LOOP;

    -- From here on the backup counts. A list of migrations from before would
    -- contradict the one that came with it.
    DROP TABLE ferrex.restoring;
    DROP TABLE IF EXISTS public._sqlx_migrations;
END $$

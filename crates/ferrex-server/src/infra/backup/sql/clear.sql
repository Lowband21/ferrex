-- Drops the tables of the schema that `ferrex.clearing` names. Each of them
-- goes at once, so that few locks are needed at a time. The mark of a restore
-- stays until the schema goes.
DO $$
DECLARE
    one text;
BEGIN
    FOR one IN
        SELECT format('%I.%I', n.nspname, c.relname)
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = current_setting('ferrex.clearing')
          AND c.relkind IN ('r', 'p') AND c.relname <> 'restoring'
    LOOP
        EXECUTE 'DROP TABLE IF EXISTS ' || one || ' CASCADE';
        COMMIT;
    END LOOP;
END $$

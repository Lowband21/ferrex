-- Moves what is there aside and begins a new schema. Its mark says that it is
-- not complete.
DO $$
BEGIN
    IF to_regnamespace('ferrex') IS NOT NULL THEN
        ALTER SCHEMA ferrex RENAME TO ferrex_replaced;
    END IF;
    CREATE SCHEMA ferrex;
    CREATE TABLE ferrex.restoring ();
END $$

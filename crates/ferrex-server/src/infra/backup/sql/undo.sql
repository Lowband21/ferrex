-- Puts back what was there before a restore that is not complete.
DO $$
BEGIN
    DROP SCHEMA ferrex CASCADE;
    IF to_regnamespace('ferrex_replaced') IS NOT NULL THEN
        ALTER SCHEMA ferrex_replaced RENAME TO ferrex;
    END IF;
END $$

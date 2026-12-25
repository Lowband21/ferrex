-- Puts back what was there before a restore that is not complete.
DO $$
BEGIN
    -- The first migration takes this function into its schema, and the second
    -- one returns it. What was there before needs it, so it must not go along.
    IF to_regprocedure('ferrex.uuid_generate_v7()') IS NOT NULL
        AND to_regprocedure('public.uuid_generate_v7()') IS NULL
    THEN
        ALTER FUNCTION ferrex.uuid_generate_v7() SET SCHEMA public;
    END IF;
    DROP SCHEMA ferrex CASCADE;
    IF to_regnamespace('ferrex_replaced') IS NOT NULL THEN
        ALTER SCHEMA ferrex_replaced RENAME TO ferrex;
    END IF;
END $$

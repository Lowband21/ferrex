-- Takes the place of the extension `pg_uuidv7`, of which the migrations use one
-- function. A database that has the extension keeps it.
DO $ferrex$
BEGIN
    IF to_regprocedure('public.uuid_generate_v7()') IS NOT NULL THEN
        RETURN;
    END IF;
    -- The first migration moves every function it finds out of this schema.
    IF to_regprocedure('ferrex.uuid_generate_v7()') IS NOT NULL THEN
        ALTER FUNCTION ferrex.uuid_generate_v7() SET SCHEMA public;
        RETURN;
    END IF;
    -- PostgreSQL 18 makes them itself.
    IF to_regprocedure('pg_catalog.uuidv7()') IS NOT NULL THEN
        CREATE FUNCTION public.uuid_generate_v7() RETURNS uuid
            LANGUAGE sql VOLATILE PARALLEL SAFE
            AS 'SELECT pg_catalog.uuidv7()';
        RETURN;
    END IF;
    -- The first six bytes of a random UUID become the time in milliseconds,
    -- and two bits turn its version from 4 into 7.
    CREATE FUNCTION public.uuid_generate_v7() RETURNS uuid
        LANGUAGE sql VOLATILE PARALLEL SAFE
        AS $body$
            SELECT encode(
                set_bit(set_bit(overlay(
                    uuid_send(gen_random_uuid())
                    PLACING substring(int8send(floor(
                        extract(epoch FROM clock_timestamp()) * 1000
                    )::bigint) FROM 3)
                    FROM 1 FOR 6
                ), 52, 1), 53, 1),
                'hex'
            )::uuid
        $body$;
END
$ferrex$;

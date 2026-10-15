-- H1: optional account Home source config; no channel/session/watch state.
DO $$
DECLARE app_schema text;
BEGIN
    SELECT n.nspname INTO app_schema FROM pg_class c
    JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE c.relname='native_home_preferences' AND c.relkind IN ('r','p')
      AND n.nspname IN ('ferrex','public')
    ORDER BY CASE WHEN n.nspname='ferrex' THEN 0 ELSE 1 END LIMIT 1;
    IF app_schema IS NULL THEN RAISE EXCEPTION 'Home schema unavailable'; END IF;
    PERFORM set_config('search_path',format('%I, public',app_schema),false);
END $$;

ALTER TABLE native_home_preferences
    ADD COLUMN source_config jsonb NOT NULL DEFAULT '{}'::jsonb
    CHECK(jsonb_typeof(source_config)='object');

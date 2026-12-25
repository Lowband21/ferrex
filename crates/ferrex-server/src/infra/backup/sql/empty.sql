-- Takes out every row that a server collects, and leaves what a new database
-- begins with. A new table is emptied without being named here. One that has
-- rows from the start has to be.
DO $$
BEGIN
    -- Everybody who writes to the catalog takes these two first. Apps refuse
    -- a revision that goes back, so it goes on.
    UPDATE ferrex.content_access_server
    SET corpus_revision = corpus_revision + 1;
    PERFORM sequence FROM ferrex.catalog_index_state FOR UPDATE;
    EXECUTE (
        SELECT 'TRUNCATE '
               || string_agg(format('%I.%I', n.nspname, c.relname), ', ')
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname IN ('public', 'ferrex') AND c.relkind = 'r'
          AND c.relname NOT IN (
              '_sqlx_migrations',
              -- Which server this is, and that its files follow it.
              'content_access_server', 'kept_outside',
              -- Settings belong to the machine, also where an earlier version
              -- looks for them.
              'auth_security_settings', 'conversion_limits',
              'discovery_model_settings', 'semantic_discovery_budget',
              'settings_moved',
              -- Who changed what outlives them all, and refuses to be emptied.
              'server_changes',
              -- What the server expects to find.
              'catalog_index_state', 'catalog_kinds', 'live_refresh_dispatch',
              'tv_authorization_capacity',
              -- Settings name who changed them last, so accounts go one by one.
              'users'
          )
          AND NOT EXISTS (
              SELECT 1 FROM pg_depend d
              WHERE d.classid = 'pg_class'::regclass
                AND d.objid = c.oid AND d.deptype = 'e'
          )
    );
    DELETE FROM ferrex.users;
END $$

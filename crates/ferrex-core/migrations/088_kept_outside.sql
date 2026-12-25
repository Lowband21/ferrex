-- The server mirrors its identity, libraries and accounts in files, so that
-- they come back after someone deletes the database (infra/keep in
-- ferrex-server). These triggers tell it when to write. They sit on the tables
-- and not in the code that changes them, so that no code path is forgotten.
CREATE FUNCTION ferrex.kept_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NOTIFY ferrex_kept;
    RETURN NULL;
END $$;

DO $$
DECLARE
    kept regclass;
BEGIN
    FOREACH kept IN ARRAY ARRAY[
        'ferrex.permissions',
        'ferrex.roles',
        'ferrex.role_permissions',
        'ferrex.user_credentials',
        'ferrex.user_roles',
        'ferrex.user_permissions',
        'ferrex.account_content_policies',
        'ferrex.account_library_grants',
        'ferrex.private_library_members'
    ]::regclass[] LOOP
        EXECUTE format(
            'CREATE TRIGGER kept_changed AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE ON %s FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed()',
            kept
        );
    END LOOP;
END $$;

-- These rows also hold what changes all the time and is not kept: when a
-- library was last scanned, when somebody last signed in, and a counter that
-- moves with every library.
CREATE TRIGGER kept_changed
AFTER INSERT OR DELETE OR TRUNCATE OR UPDATE OF
    id, name, library_type, paths, scan_interval_minutes, enabled, created_at,
    auto_scan, watch_for_changes, analyze_on_scan, max_retry_attempts,
    movie_ref_batch_size, private_owner_id
ON ferrex.libraries
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

CREATE TRIGGER kept_changed
AFTER INSERT OR DELETE OR TRUNCATE OR UPDATE OF
    id, username, display_name, created_at, avatar_url, is_active, email,
    preferences
ON ferrex.users
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

CREATE TRIGGER kept_changed
AFTER INSERT OR DELETE OR TRUNCATE OR UPDATE OF server_id
ON ferrex.content_access_server
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.kept_changed();

-- Set once this database goes with the files. Only then are they written over,
-- and an empty database that has it was emptied on purpose.
CREATE TABLE ferrex.kept_outside (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    since timestamp with time zone NOT NULL DEFAULT now(),
    -- The database came back from an older backup and has not caught up with
    -- the files yet. Until then they are not written over.
    files_newer boolean NOT NULL DEFAULT false
);

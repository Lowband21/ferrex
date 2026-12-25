-- One record of what people change on this server. admin_actions and
-- security_audit_log knew only account edits, nobody could read them, and
-- resets and account deletions took their rows away. Both tables stay as they
-- are, but nothing writes to them any more.
CREATE TABLE ferrex.server_changes (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    -- The moment itself, so that what one request changes stays in order.
    changed_at timestamp with time zone NOT NULL DEFAULT clock_timestamp(),
    -- Empty when the server itself acted. The name outlives the account.
    actor_id uuid REFERENCES ferrex.users(id) ON DELETE SET NULL,
    actor_name text,
    address inet,
    device text,
    action text NOT NULL CHECK (action ~ '^[a-z_]+\.[a-z_]+$'),
    target_kind text NOT NULL,
    target_id text,
    target_name text,
    summary text NOT NULL,
    before jsonb,
    after jsonb,
    -- Libraries that the summary or the values name. Whoever may not see one
    -- of them gets the row without these details.
    library_ids uuid[] NOT NULL DEFAULT '{}',
    -- One of them was private. Nothing else tells once it is gone.
    private boolean NOT NULL DEFAULT false,
    -- Keeps a repeated request from being recorded twice.
    operation_id uuid
);
CREATE INDEX server_changes_newest
    ON ferrex.server_changes (changed_at DESC, id DESC);
CREATE UNIQUE INDEX server_changes_once
    ON ferrex.server_changes (action, operation_id)
    WHERE operation_id IS NOT NULL;

CREATE FUNCTION ferrex.keep_server_changes() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        -- Deleting an account takes only the link to it away.
        IF NEW.actor_id IS NULL
           AND to_jsonb(NEW) - 'actor_id' = to_jsonb(OLD) - 'actor_id' THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'recorded changes cannot be altered or removed';
END $$;
CREATE TRIGGER server_changes_stay
BEFORE UPDATE OR DELETE ON ferrex.server_changes
FOR EACH ROW EXECUTE FUNCTION ferrex.keep_server_changes();
CREATE TRIGGER server_changes_stay_together
BEFORE TRUNCATE ON ferrex.server_changes
FOR EACH STATEMENT EXECUTE FUNCTION ferrex.keep_server_changes();

-- An account edit left a row in both old tables, in one transaction and so at
-- the same time. Only security_audit_log kept it when the administrator was
-- deleted. Ids are compared as text: a damaged one must not stop the server.
WITH edits AS (
    SELECT s.id, s.created_at, s.event_data->>'actor_id' AS actor,
           COALESCE(s.event_data->>'target_user_id', s.user_id::text) AS target,
           'user.' || CASE s.event_type
               WHEN 'user_created' THEN 'create'
               WHEN 'user_updated' THEN 'update'
               ELSE 'delete'
           END AS action,
           s.ip_address, s.user_agent
    FROM ferrex.security_audit_log s
    WHERE s.event_type IN ('user_created', 'user_updated', 'user_deleted')
      AND s.success
    UNION ALL
    SELECT a.id, COALESCE(a.created_at, now()), a.admin_id::text,
           a.target_id::text, a.action_type, a.ip_address, NULL
    FROM ferrex.admin_actions a
    WHERE a.action_type IN ('user.create', 'user.update', 'user.delete')
      AND NOT EXISTS (
          SELECT 1 FROM ferrex.security_audit_log s
          WHERE s.created_at = a.created_at
            AND s.event_data->>'target_user_id' = a.target_id::text
      )
)
INSERT INTO ferrex.server_changes (
    id, changed_at, actor_id, actor_name, address, device, action,
    target_kind, target_id, target_name, summary
)
SELECT e.id, e.created_at, actor.id,
       COALESCE(actor.username::text,
                CASE WHEN e.actor IS NOT NULL THEN 'deleted account' END),
       e.ip_address, e.user_agent, e.action, 'user', e.target,
       target.username::text,
       CASE e.action
           WHEN 'user.create' THEN 'Created '
           WHEN 'user.update' THEN 'Changed '
           ELSE 'Deleted '
       END || COALESCE('the account ' || target.username::text, 'an account')
FROM edits e
LEFT JOIN ferrex.users actor ON actor.id::text = e.actor
LEFT JOIN ferrex.users target ON target.id::text = e.target;

-- A backup from before this table was restored. The restore put here what had
-- been recorded since (infra/backup in ferrex-server).
DO $$
BEGIN
    IF to_regclass('ferrex_kept.server_changes') IS NOT NULL THEN
        INSERT INTO ferrex.server_changes (
            id, changed_at, actor_id, actor_name, address, device, action,
            target_kind, target_id, target_name, summary, before, after,
            library_ids, private, operation_id
        )
        SELECT id, changed_at, actor_id, actor_name, address, device, action,
               target_kind, target_id, target_name, summary, before, after,
               library_ids, private, operation_id
        FROM ferrex_kept.server_changes
        ON CONFLICT DO NOTHING;
        DROP SCHEMA ferrex_kept CASCADE;
    END IF;
END $$;

-- Playing asks for a permission from now on, and that comes with a role.
-- Whoever signed up by themselves on an older server got none, so they get
-- the ordinary one.
INSERT INTO ferrex.user_roles (user_id, role_id)
SELECT account.id, ordinary.id
FROM ferrex.users account
JOIN ferrex.roles ordinary ON ordinary.name = 'user'
WHERE NOT EXISTS (
    SELECT 1 FROM ferrex.user_roles had WHERE had.user_id = account.id
);

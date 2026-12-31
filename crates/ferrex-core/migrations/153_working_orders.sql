-- The older library-specific lease projection remains available to clients
-- that can play only one family. Cross-library snapshots have no lease, path,
-- display metadata, library-wide owner, stream URL or session credential.
CREATE TABLE ferrex.working_orders (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    change_id uuid NOT NULL,
    writer uuid NOT NULL,
    libraries uuid[] NOT NULL CHECK (cardinality(libraries) > 0),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot) = 'object'),
    -- Progress updates do not rewrite the order, including large imports.
    cursor_state jsonb CHECK (jsonb_typeof(cursor_state) = 'object'),
    target jsonb NOT NULL CHECK (jsonb_typeof(target) = 'object'),
    cursor_index integer NOT NULL,
    total integer NOT NULL CHECK (total BETWEEN 1 AND 32768),
    show_recent boolean NOT NULL,
    protected_until timestamptz,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (account_id, id),
    CHECK (cursor_index >= 0 AND cursor_index < total)
);
CREATE INDEX working_orders_recent
    ON ferrex.working_orders(account_id,updated_at DESC,id);
CREATE INDEX working_orders_expiry
    ON ferrex.working_orders(updated_at);

-- A restore reads one page plus its occurrence metadata by primary key.
-- Large imported queues must not re-read the entire sequence on every page.
CREATE TABLE ferrex.working_order_pages (
    account_id uuid NOT NULL,
    id uuid NOT NULL,
    page integer NOT NULL CHECK (page BETWEEN 0 AND 511),
    body jsonb NOT NULL CHECK (jsonb_typeof(body) = 'object'),
    PRIMARY KEY (account_id, id, page),
    FOREIGN KEY (account_id, id) REFERENCES ferrex.working_orders(account_id, id)
        ON DELETE CASCADE
);

-- Vanished libraries must not leave an outline in another account's history.
CREATE FUNCTION ferrex.drop_working_order_library() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM ferrex.working_orders WHERE OLD.id = ANY(libraries);
    RETURN OLD;
END;
$$;
CREATE TRIGGER working_order_library_removed AFTER DELETE ON ferrex.libraries
    FOR EACH ROW EXECUTE FUNCTION ferrex.drop_working_order_library();

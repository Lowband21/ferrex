CREATE SCHEMA IF NOT EXISTS ferrex;

DO $$
DECLARE
    app_schema text;
BEGIN
    SELECT n.nspname
    INTO app_schema
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relname = 'libraries'
      AND c.relkind IN ('r', 'p')
      AND n.nspname IN ('ferrex', 'public')
    ORDER BY CASE WHEN n.nspname = 'ferrex' THEN 0 ELSE 1 END
    LIMIT 1;

    IF app_schema IS NULL THEN
        app_schema := 'ferrex';
    END IF;

    PERFORM set_config('search_path', format('%I, public', app_schema), false);
END $$;

-- Stable presentation is separate from channel definition/session documents.
ALTER TABLE channels ADD COLUMN artwork jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(artwork)='object');
CREATE TABLE artwork_uploads (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    iid uuid NOT NULL UNIQUE,
    input_hash text NOT NULL,
    token text NOT NULL,
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) <= 8388608),
    width integer NOT NULL CHECK(width BETWEEN 1 AND 2048),
    height integer NOT NULL CHECK(height BETWEEN 1 AND 2048),
    expires_at timestamptz NOT NULL DEFAULT now() + interval '24 hours',
    channel_id uuid REFERENCES channels(id) ON DELETE CASCADE,
    collection_id uuid REFERENCES collection_definitions(id) ON DELETE CASCADE,
    CHECK (num_nonnulls(channel_id,collection_id)<=1)
);
CREATE INDEX artwork_uploads_token ON artwork_uploads(token);
CREATE INDEX artwork_uploads_owner ON artwork_uploads(owner_id);
CREATE TABLE artwork_commands (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    command_id uuid NOT NULL,
    request jsonb NOT NULL,
    entity_kind text NOT NULL,
    entity_id uuid NOT NULL,
    response jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,command_id)
);
CREATE FUNCTION artwork_document_references(doc jsonb, iid uuid) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT COALESCE(doc->'poster'->>'iid'=iid::text OR doc->'backdrop'->>'iid'=iid::text OR doc->'thumbnail'->>'iid'=iid::text, false);
$$;
CREATE FUNCTION artwork_account_can_read_asset(account uuid, asset uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM users WHERE id=account AND is_active) AND EXISTS (SELECT 1 FROM artwork_uploads a WHERE a.iid=asset AND (
        EXISTS (SELECT 1 FROM channels c WHERE c.id=a.channel_id AND c.owner_id=account AND artwork_document_references(c.artwork,a.iid))
        OR EXISTS (SELECT 1 FROM collection_definitions c WHERE c.id=a.collection_id AND c.deleted_at IS NULL
            AND (c.owner_user_id=account OR c.visibility<>'private')
            AND (c.library_id IS NULL OR content_account_can_read_library(account,c.library_id))
            AND (c.kind<>'system' OR EXISTS (SELECT 1 FROM collection_shelf_placements sp WHERE sp.collection_id=c.id AND (sp.scope_user_id IS NULL OR sp.scope_user_id=account)))
            AND artwork_document_references(c.artwork->'presentation',a.iid))
    ));
$$;
-- Add asset authorization only to image delivery, never to media/library access.
ALTER FUNCTION content_account_can_read_image(uuid,uuid) RENAME TO content_account_can_read_catalog_image;
CREATE FUNCTION content_account_can_read_image(account uuid,iid uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT content_account_can_read_catalog_image(account,iid) OR artwork_account_can_read_asset(account,iid);
$$;
ALTER FUNCTION content_account_can_read_blob(uuid,text) RENAME TO content_account_can_read_catalog_blob;
CREATE FUNCTION content_account_can_read_blob(account uuid,token text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT content_account_can_read_catalog_blob(account,token) OR EXISTS (SELECT 1 FROM artwork_uploads a WHERE a.token=$2 AND artwork_account_can_read_asset(account,a.iid));
$$;
CREATE INDEX artwork_commands_retention ON artwork_commands(created_at);
CREATE INDEX artwork_uploads_expiry ON artwork_uploads(expires_at) WHERE channel_id IS NULL AND collection_id IS NULL;

-- Entity row serialization makes cleanup atomic with every replacement or soft
-- deletion, including writes through older collection-management paths.
CREATE FUNCTION artwork_cleanup_entity_assets() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='channels' THEN
        DELETE FROM artwork_uploads WHERE channel_id=NEW.id AND NOT artwork_document_references(NEW.artwork,iid);
    ELSE
        DELETE FROM artwork_uploads WHERE collection_id=NEW.id AND (NEW.deleted_at IS NOT NULL OR NOT artwork_document_references(NEW.artwork->'presentation',iid));
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER artwork_channel_cleanup AFTER UPDATE OF artwork ON channels FOR EACH ROW EXECUTE FUNCTION artwork_cleanup_entity_assets();
CREATE TRIGGER artwork_collection_cleanup AFTER UPDATE OF artwork,deleted_at ON collection_definitions FOR EACH ROW EXECUTE FUNCTION artwork_cleanup_entity_assets();

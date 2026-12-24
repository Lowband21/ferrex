-- The built-in user role previously exposed the administrative directory.
-- Preserve individually granted permissions and custom roles.
DELETE FROM ferrex.role_permissions rp
USING ferrex.roles r, ferrex.permissions p
WHERE r.id=rp.role_id AND r.name='user' AND r.is_system
  AND p.id=rp.permission_id AND p.name='users:read';

-- An old 'shared' row has no recorded recipients. It is visible only to
-- its owner until an audience has been chosen explicitly.
CREATE TABLE ferrex.collection_recipients (
    collection_id uuid NOT NULL REFERENCES ferrex.collection_definitions(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    PRIMARY KEY (collection_id, user_id)
);
CREATE INDEX collection_recipient_items ON ferrex.collection_recipients(user_id,collection_id);

-- Check membership before pagination, counts or artwork. A saved Browse
-- expression can only run when its complete library scope is authorized.
CREATE FUNCTION ferrex.collection_visible_to(c ferrex.collection_definitions, account uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT (c.owner_user_id=account OR c.visibility IN ('public','system') OR
        (c.visibility='shared' AND EXISTS (
            SELECT 1 FROM ferrex.collection_recipients r
            WHERE r.collection_id=c.id AND r.user_id=account)))
        AND (c.definition_engine<>'browse_query_v1' OR NOT EXISTS (
            SELECT 1 FROM ferrex.collection_browse_queries q,
                jsonb_array_elements_text(q.query_json #> '{filters,library_ids}') AS lib
            WHERE q.collection_id=c.id AND NOT ferrex.content_account_can_read_library(account,lib::uuid)
        ));
$$;

-- A legacy editor can make a collection private. Never retain grants for
-- a later change of audience, owner or lifecycle.
CREATE FUNCTION ferrex.clear_collection_recipients() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM ferrex.collection_recipients WHERE collection_id=NEW.id;
    RETURN NEW;
END;
$$;
CREATE TRIGGER collection_recipient_cleanup
AFTER UPDATE OF visibility,owner_user_id,deleted_at ON ferrex.collection_definitions
FOR EACH ROW WHEN (NEW.visibility<>'shared' OR NEW.owner_user_id IS DISTINCT FROM OLD.owner_user_id
                  OR NEW.deleted_at IS NOT NULL)
EXECUTE FUNCTION ferrex.clear_collection_recipients();

CREATE OR REPLACE FUNCTION ferrex.artwork_account_can_read_asset(account uuid, asset uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM ferrex.users WHERE id=account AND is_active)
      AND EXISTS (SELECT 1 FROM ferrex.artwork_uploads a WHERE a.iid=asset AND (
        EXISTS (SELECT 1 FROM ferrex.channels c WHERE c.id=a.channel_id AND c.owner_id=account
            AND ferrex.artwork_document_references(c.artwork,a.iid))
        OR EXISTS (SELECT 1 FROM ferrex.collection_definitions c WHERE c.id=a.collection_id AND c.deleted_at IS NULL
            AND ferrex.collection_visible_to(c,account)
            AND (c.library_id IS NULL OR ferrex.content_account_can_read_library(account,c.library_id))
            AND (c.kind<>'system' OR EXISTS (SELECT 1 FROM ferrex.collection_shelf_placements sp
                WHERE sp.collection_id=c.id AND (sp.scope_user_id IS NULL OR sp.scope_user_id=account)))
            AND ferrex.artwork_document_references(c.artwork->'presentation',a.iid))
    ));
$$;

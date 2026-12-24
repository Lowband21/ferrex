-- A channel ID continues to identify one authored programme on this server.
-- Viewer rows exist only after an explicit playback command. The existing
-- watch ledger, cursors, activity and receipts are keyed by (account, id).
ALTER TABLE ferrex.artwork_uploads DROP CONSTRAINT artwork_uploads_channel_id_fkey;
ALTER TABLE ferrex.channels DROP CONSTRAINT channels_pkey;
ALTER TABLE ferrex.channels
    ADD PRIMARY KEY (id,owner_id),
    ADD COLUMN published_by uuid,
    ADD COLUMN visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private','public','shared')),
    ADD COLUMN sharing_revision bigint NOT NULL DEFAULT 1 CHECK (sharing_revision > 0),
    ADD COLUMN viewer_template jsonb,
    ADD CONSTRAINT channel_single_author CHECK (
        published_by IS NULL OR (published_by<>owner_id AND visibility='private' AND viewer_template IS NULL)
    );
CREATE UNIQUE INDEX channel_authored_id ON ferrex.channels(id) WHERE published_by IS NULL;
CREATE INDEX published_channels ON ferrex.channels(visibility,id) WHERE visibility<>'private';
ALTER TABLE ferrex.artwork_uploads ADD FOREIGN KEY (owner_id,channel_id)
    REFERENCES ferrex.channels(owner_id,id) ON DELETE CASCADE;

CREATE TABLE ferrex.channel_recipients (
    channel_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    PRIMARY KEY (channel_id,user_id),
    FOREIGN KEY (owner_id,channel_id) REFERENCES ferrex.channels(owner_id,id) ON DELETE CASCADE,
    CHECK (owner_id<>user_id)
);
CREATE INDEX channel_recipient_items ON ferrex.channel_recipients(user_id,channel_id);

-- Give the unopened programme stable, distinct session and lineup identities
-- per reader. These identifiers are for equality only. Playback still requires
-- an authenticated command, a registered device and a newly issued ticket.
CREATE FUNCTION ferrex.initial_channel_document(template jsonb, reader uuid)
RETURNS jsonb LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT jsonb_set(
        jsonb_set(template,'{session,id}',to_jsonb(md5(reader::text || (template #>> '{session,id}'))::uuid)),
        CASE WHEN template->>'kind'='personal' THEN '{session,round,round_id}'::text[]
             ELSE '{session,lineup,id}'::text[] END,
        to_jsonb(md5((template #>> '{session,id}') || reader::text)::uuid)
    );
$$;

-- The audience never grants library rights or access to a private source.
-- Finite programmes are published as concrete lineups, with no private rule,
-- proposal or collection evidence. Personal programmes re-evaluate live
-- sources as the reader and require access to each such source.
CREATE FUNCTION ferrex.channel_sources_visible(template jsonb, reader uuid)
RETURNS boolean LANGUAGE sql STABLE STRICT AS $$
    SELECT CASE WHEN template->>'kind'='personal' THEN NOT EXISTS (
        SELECT 1 FROM jsonb_array_elements(template #> '{definition,sources}') AS inputs(entry)
        WHERE NOT CASE inputs.entry #>> '{source,kind}'
            WHEN 'series' THEN EXISTS (
                SELECT 1 FROM ferrex.series s
                WHERE s.id=(inputs.entry #>> '{source,media_id,Series}')::uuid
                  AND ferrex.content_account_can_read_library(reader,s.library_id))
            WHEN 'collection' THEN EXISTS (
                SELECT 1 FROM ferrex.collection_definitions d
                WHERE d.id=(inputs.entry #>> '{source,collection_id}')::uuid
                  AND d.deleted_at IS NULL AND d.archived_at IS NULL
                  AND d.owner_type='user' AND d.kind<>'system'
                  AND ferrex.collection_visible_to(d,reader)
                  AND (d.library_id IS NULL OR ferrex.content_account_can_read_library(reader,d.library_id)))
            ELSE false END
    ) ELSE ferrex.content_account_can_read_channel_preview(reader,template #> '{definition,preview}') END;
$$;

-- Read both kinds through this projection, including Home, artwork, connected
-- playback and receipt replays. No published document contains author state.
-- Readers with no local session are projected directly from the template,
-- including users who join the server after a programme becomes public.
CREATE VIEW ferrex.readable_channels AS
    SELECT c.id,c.owner_id,c.created_at,c.document,c.artwork,c.last_watched_ms,
           c.published_by,c.visibility,c.sharing_revision,c.personal_archived
    FROM ferrex.channels c WHERE c.published_by IS NULL
    UNION ALL
    SELECT c.id,u.id,c.created_at,
           COALESCE(v.document,ferrex.initial_channel_document(c.viewer_template,u.id)),
           c.artwork,v.last_watched_ms,c.owner_id,c.visibility,c.sharing_revision,c.personal_archived
    FROM ferrex.channels c
    JOIN ferrex.users u ON u.id<>c.owner_id AND u.is_active
    LEFT JOIN ferrex.channels v ON v.id=c.id AND v.owner_id=u.id AND v.published_by=c.owner_id
    WHERE c.published_by IS NULL AND c.visibility<>'private'
      AND c.viewer_template IS NOT NULL
      AND c.document #>> '{definition,archived}'='false'
      AND (c.visibility='public' OR EXISTS (
          SELECT 1 FROM ferrex.channel_recipients r
          WHERE r.owner_id=c.owner_id AND r.channel_id=c.id AND r.user_id=u.id))
      AND ferrex.channel_sources_visible(c.viewer_template,u.id);

CREATE OR REPLACE FUNCTION ferrex.artwork_account_can_read_asset(account uuid, asset uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM ferrex.users WHERE id=account AND is_active)
      AND EXISTS (SELECT 1 FROM ferrex.artwork_uploads a WHERE a.iid=asset AND (
        EXISTS (SELECT 1 FROM ferrex.readable_channels c WHERE c.id=a.channel_id AND c.owner_id=account
            AND ferrex.artwork_document_references(c.artwork,a.iid))
        OR EXISTS (SELECT 1 FROM ferrex.collection_definitions c WHERE c.id=a.collection_id AND c.deleted_at IS NULL
            AND ferrex.collection_visible_to(c,account)
            AND (c.library_id IS NULL OR ferrex.content_account_can_read_library(account,c.library_id))
            AND (c.kind<>'system' OR EXISTS (SELECT 1 FROM ferrex.collection_shelf_placements sp
                WHERE sp.collection_id=c.id AND (sp.scope_user_id IS NULL OR sp.scope_user_id=account)))
            AND ferrex.artwork_document_references(c.artwork->'presentation',a.iid))
    ));
$$;

-- Closing access also retires the current device's authority. Never erase the
-- viewer's own history. Resolve the final set of recipients at commit, so
-- replacing a selection does not interrupt people who kept their access.
CREATE FUNCTION ferrex.close_unreadable_channels(programme uuid, source_id uuid, reader uuid)
RETURNS void LANGUAGE sql AS $$
    WITH revoked AS (
        UPDATE ferrex.channel_modes m SET document=m.document || jsonb_build_object(
            'device_id',NULL,'active_channel_id',NULL,
            'revision',(m.document->>'revision')::bigint+1,
            'generation',(m.document->>'generation')::bigint+1),updated_at=now()
        FROM ferrex.channels local
        WHERE local.owner_id=m.owner_id AND local.published_by IS NOT NULL
          AND local.id=(m.document->>'active_channel_id')::uuid
          AND (reader IS NULL OR local.owner_id=reader)
          AND (local.id=programme OR (source_id IS NOT NULL AND
              local.document #> '{definition,sources}' @> jsonb_build_array(
                 jsonb_build_object('source',jsonb_build_object('collection_id',source_id)))))
          AND NOT EXISTS (SELECT 1 FROM ferrex.readable_channels r
                          WHERE r.owner_id=m.owner_id AND r.id=local.id)
        RETURNING local.id,local.owner_id
    )
    UPDATE ferrex.channels c SET document=jsonb_set(c.document,'{session}',
        (c.document->'session') || jsonb_build_object(
            'ticket',NULL,'status','paused',
            'revision',(c.document #>> '{session,revision}')::bigint+1)),updated_at=now()
    FROM revoked WHERE c.owner_id=revoked.owner_id AND c.id=revoked.id;
$$;
CREATE FUNCTION ferrex.close_revoked_collection_channels() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='collection_recipients' THEN
        PERFORM ferrex.close_unreadable_channels(NULL,OLD.collection_id,OLD.user_id);
    ELSE
        PERFORM ferrex.close_unreadable_channels(NULL,OLD.id,NULL);
    END IF;
    RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER close_revoked_collection_access
AFTER DELETE ON ferrex.collection_recipients DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION ferrex.close_revoked_collection_channels();
CREATE CONSTRAINT TRIGGER close_archived_collection_access
AFTER UPDATE ON ferrex.collection_definitions DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW WHEN (NEW.visibility IS DISTINCT FROM OLD.visibility OR NEW.archived_at IS DISTINCT FROM OLD.archived_at
                   OR NEW.deleted_at IS DISTINCT FROM OLD.deleted_at)
EXECUTE FUNCTION ferrex.close_revoked_collection_channels();

-- Published rows disappear on account deletion. Local playback history has
-- its own owner and can outlive the programme, but its device must retire.
CREATE FUNCTION ferrex.close_deleted_channel() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM ferrex.close_unreadable_channels(OLD.id,NULL,NULL);
    RETURN NULL;
END;
$$;
CREATE TRIGGER close_deleted_channel_access
AFTER DELETE ON ferrex.channels FOR EACH ROW WHEN (OLD.published_by IS NULL AND OLD.visibility<>'private')
EXECUTE FUNCTION ferrex.close_deleted_channel();

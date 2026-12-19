-- Existing roots retain their role and access policy. New private roots must
-- have an owner at INSERT time, before the first scan or publication.
ALTER TABLE ferrex.libraries
    DROP CONSTRAINT libraries_library_type_check,
    ADD COLUMN private_owner_id uuid REFERENCES ferrex.users(id) ON DELETE RESTRICT,
    ADD CONSTRAINT libraries_library_type_check CHECK (library_type IN (
        'movies', 'tvshows', 'personal_videos', 'creator_videos', 'music',
        'audiobooks', 'podcasts', 'books', 'comics', 'photos'
    )),
    ADD CONSTRAINT libraries_personal_owner CHECK (
        (library_type = 'personal_videos') = (private_owner_id IS NOT NULL)
    ),
    ADD UNIQUE (id, private_owner_id),
    ADD UNIQUE (id, library_type);

-- Never broaden the audience of an existing private library with a generic
-- settings update. Reclassification requires an explicit data migration.
CREATE FUNCTION ferrex.catalog_preserve_library_identity() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.library_type IS DISTINCT FROM OLD.library_type OR
       NEW.private_owner_id IS DISTINCT FROM OLD.private_owner_id THEN
        RAISE EXCEPTION 'library family and owner are immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_preserve_library_identity
BEFORE UPDATE OF library_type, private_owner_id ON ferrex.libraries
FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_preserve_library_identity();

-- A share is an additional requirement, never a bypass of account policy.
-- An ordinary "all libraries" grant cannot by itself reveal a private root.
CREATE TABLE ferrex.private_library_members (
    library_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    account_id uuid NOT NULL REFERENCES ferrex.account_content_policies(account_id) ON DELETE CASCADE,
    PRIMARY KEY (library_id, account_id),
    FOREIGN KEY (library_id, owner_id) REFERENCES ferrex.libraries(id, private_owner_id) ON DELETE CASCADE,
    CHECK (owner_id <> account_id)
);
CREATE INDEX private_library_members_by_account
    ON ferrex.private_library_members(account_id, library_id);

CREATE FUNCTION ferrex.catalog_membership_changed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.account_content_policies
       SET revision = revision + 1, updated_at = now()
     WHERE account_id IN (OLD.account_id, NEW.account_id);
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_membership_changed
AFTER INSERT OR UPDATE OR DELETE ON ferrex.private_library_members
FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_membership_changed();

CREATE OR REPLACE FUNCTION ferrex.content_account_can_read_library(p_account uuid, p_library uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1
        FROM ferrex.account_content_policies p
        JOIN ferrex.users u ON u.id = p.account_id
        JOIN ferrex.libraries l ON l.id = p_library
        WHERE p.account_id = p_account AND u.is_active
          AND (p.all_libraries OR EXISTS (
              SELECT 1 FROM ferrex.account_library_grants g
              WHERE g.account_id = p_account AND g.library_id = p_library
          ))
          AND (l.private_owner_id IS NULL OR l.private_owner_id = p_account OR EXISTS (
              SELECT 1 FROM ferrex.private_library_members m
              WHERE m.account_id = p_account AND m.library_id = p_library
          ))
    )
$$;

-- An administrative policy is a complete replacement document. A reviewer
-- outside an explicit private grant's audience must neither discover its ID
-- nor inadvertently erase the grant with a partial update.
CREATE FUNCTION ferrex.content_can_review_policy(p_actor uuid, p_target uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (
        SELECT FROM ferrex.account_library_grants g
        JOIN ferrex.libraries l ON l.id=g.library_id
        WHERE g.account_id=p_target AND l.private_owner_id IS NOT NULL
          AND NOT ferrex.content_account_can_read_library(p_actor,g.library_id)
    )
$$;

CREATE FUNCTION ferrex.content_library_ids(p_account uuid) RETURNS uuid[]
LANGUAGE sql STABLE AS $$
    SELECT ARRAY(SELECT l.id FROM ferrex.libraries l
                 WHERE ferrex.content_account_can_read_library(p_account, l.id)
                 ORDER BY l.id)
$$;

-- Global services return unfiltered aggregates or paths. Keep requiring the
-- administrative account policy as well as actual access to every library.
CREATE FUNCTION ferrex.content_can_read_all_libraries(p_account uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM ferrex.account_content_policies p
        JOIN ferrex.users u ON u.id = p.account_id
        WHERE u.is_active AND p.account_id = p_account AND p.all_libraries
          AND NOT EXISTS (
              SELECT 1 FROM ferrex.libraries l
              WHERE NOT ferrex.content_account_can_read_library(p_account, l.id)
          )
    )
$$;

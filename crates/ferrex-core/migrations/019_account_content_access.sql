-- Account policy is server-owned. Existing and newly administered accounts keep
-- all-library access until an administrator explicitly restricts them.
CREATE TABLE content_access_server (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    server_id uuid NOT NULL DEFAULT uuidv7(),
    corpus_revision bigint NOT NULL DEFAULT 1 CHECK (corpus_revision > 0)
);
INSERT INTO content_access_server (singleton) VALUES (true);

CREATE TABLE account_content_policies (
    account_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    all_libraries boolean NOT NULL DEFAULT true,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid REFERENCES users(id) ON DELETE SET NULL
);
CREATE TABLE account_library_grants (
    account_id uuid NOT NULL REFERENCES account_content_policies(account_id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (account_id, library_id)
);
INSERT INTO account_content_policies (account_id) SELECT id FROM users;

CREATE FUNCTION initialize_account_content_policy() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO account_content_policies (account_id) VALUES (NEW.id);
    RETURN NEW;
END;
$$;
CREATE TRIGGER account_content_policy_on_create AFTER INSERT ON users
    FOR EACH ROW EXECUTE FUNCTION initialize_account_content_policy();

-- Changing library membership invalidates verification snapshots even for
-- accounts whose all-library setting did not change.
CREATE FUNCTION advance_content_corpus_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE content_access_server SET corpus_revision = corpus_revision + 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER content_corpus_libraries_changed AFTER INSERT OR DELETE ON libraries
    FOR EACH STATEMENT EXECUTE FUNCTION advance_content_corpus_revision();

-- Look up an immutable blob token without scanning the full image cache.
CREATE INDEX cached_images_blob_token_idx ON cached_images ((encode(digest(integrity, 'sha256'), 'hex')));

-- Durable JSON channel lineups and receipts are alternate media read surfaces.
-- These predicates run in SQL before loading cached documents into the server.
CREATE FUNCTION content_account_can_read_library(p_account uuid, p_library uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM account_content_policies p JOIN users u ON u.id = p.account_id
        JOIN libraries l ON l.id = p_library
        WHERE p.account_id = p_account AND u.is_active AND
            (p.all_libraries OR EXISTS (SELECT 1 FROM account_library_grants g
              WHERE g.account_id = p_account AND g.library_id = p_library))
    );
$$;
CREATE FUNCTION content_account_can_read_media(p_account uuid, p_media uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT library_id FROM movie_references WHERE id = p_media AND content_account_can_read_library(p_account, library_id)
        UNION ALL SELECT library_id FROM series WHERE id = p_media AND content_account_can_read_library(p_account, library_id)
        UNION ALL SELECT library_id FROM season_references WHERE id = p_media AND content_account_can_read_library(p_account, library_id)
        UNION ALL SELECT s.library_id FROM episode_references er JOIN series s ON s.id = er.series_id
          WHERE er.id = p_media AND content_account_can_read_library(p_account, s.library_id)
        UNION ALL SELECT library_id FROM media_files WHERE (id = p_media OR media_id = p_media) AND content_account_can_read_library(p_account, library_id)
    );
$$;
CREATE FUNCTION content_account_can_read_entries(p_account uuid, p_entries jsonb)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (
        SELECT 1 FROM jsonb_array_elements(COALESCE(p_entries, '[]'::jsonb)) entry
        WHERE NOT content_account_can_read_media(p_account, COALESCE(
            entry->'media_id'->>'Movie', entry->'media_id'->>'Series',
            entry->'media_id'->>'Season', entry->'media_id'->>'Episode')::uuid)
    );
$$;
CREATE FUNCTION content_account_can_read_channel_preview(p_account uuid, p_preview jsonb)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT content_account_can_read_library(p_account, (p_preview->'request'->>'library_id')::uuid)
        AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements_text(COALESCE(p_preview->'request'->'additional_library_ids', '[]'::jsonb)) id
            WHERE NOT content_account_can_read_library(p_account, id::uuid))
        AND content_account_can_read_entries(p_account, p_preview->'entries');
$$;
ALTER TABLE channel_receipts ADD COLUMN content_policy_revision bigint NOT NULL DEFAULT 1;
ALTER TABLE channel_receipts ADD COLUMN content_corpus_revision bigint NOT NULL DEFAULT 1;

CREATE FUNCTION content_account_can_read_image(p_account uuid, p_iid uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
WITH permitted_scope AS (
    SELECT ARRAY(SELECT l.id FROM libraries l WHERE content_account_can_read_library(p_account, l.id)) AS permitted
)
SELECT EXISTS (SELECT 1 FROM tmdb_image_variants iv CROSS JOIN permitted_scope WHERE iv.id = p_iid AND (
    EXISTS (SELECT 1 FROM movie_metadata m WHERE (m.primary_poster_image_id = iv.id OR m.primary_backdrop_image_id = iv.id) AND m.library_id = ANY(permitted))
    OR EXISTS (SELECT 1 FROM series_metadata m JOIN series s ON s.id = m.series_id WHERE (m.primary_poster_image_id = iv.id OR m.primary_backdrop_image_id = iv.id) AND s.library_id = ANY(permitted))
    OR EXISTS (SELECT 1 FROM season_metadata m JOIN season_references s ON s.id = m.season_id WHERE m.primary_poster_image_id = iv.id AND s.library_id = ANY(permitted))
    OR EXISTS (SELECT 1 FROM episode_metadata m JOIN episode_references e ON e.id = m.episode_id JOIN series s ON s.id = e.series_id WHERE m.primary_thumbnail_image_id = iv.id AND s.library_id = ANY(permitted))
    OR (iv.media_type = 'movie' AND EXISTS (SELECT 1 FROM movie_references r WHERE r.id = iv.media_id AND r.library_id = ANY(permitted)))
    OR (iv.media_type = 'series' AND EXISTS (SELECT 1 FROM series r WHERE r.id = iv.media_id AND r.library_id = ANY(permitted)))
    OR (iv.media_type = 'season' AND EXISTS (SELECT 1 FROM season_references r WHERE r.id = iv.media_id AND r.library_id = ANY(permitted)))
    OR (iv.media_type = 'episode' AND EXISTS (SELECT 1 FROM episode_references r JOIN series s ON s.id = r.series_id WHERE r.id = iv.media_id AND s.library_id = ANY(permitted)))
    OR (iv.media_type = 'person' AND (
        EXISTS (SELECT 1 FROM movie_cast c WHERE c.person_id = iv.media_id AND c.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM movie_crew c WHERE c.person_id = iv.media_id AND c.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM series_cast c JOIN series s ON s.id = c.series_id WHERE c.person_id = iv.media_id AND s.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM series_crew c JOIN series s ON s.id = c.series_id WHERE c.person_id = iv.media_id AND s.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM episode_cast c JOIN episode_references e ON e.id = c.episode_id JOIN series s ON s.id = e.series_id WHERE c.person_id = iv.media_id AND s.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM episode_guest_stars c JOIN episode_references e ON e.id = c.episode_id JOIN series s ON s.id = e.series_id WHERE c.person_id = iv.media_id AND s.library_id = ANY(permitted))
        OR EXISTS (SELECT 1 FROM episode_crew c JOIN episode_references e ON e.id = c.episode_id JOIN series s ON s.id = e.series_id WHERE c.person_id = iv.media_id AND s.library_id = ANY(permitted))
    ))
));
$$;
CREATE FUNCTION content_account_can_read_blob(p_account uuid, p_token text)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM cached_images c
        WHERE encode(digest(c.integrity, 'sha256'), 'hex') = p_token
          AND content_account_can_read_image(p_account, c.image_id));
$$;

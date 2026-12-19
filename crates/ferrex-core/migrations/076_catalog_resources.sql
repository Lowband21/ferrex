-- The catalog owns resources and user-facing identities independently.
-- Library-qualified references prevent an asset, selection or credit in one
-- audience from being attached to an item in another.
CREATE TABLE ferrex.catalog_kinds (
    kind text PRIMARY KEY,
    family varchar(20) NOT NULL,
    UNIQUE (kind, family)
);
INSERT INTO ferrex.catalog_kinds(kind, family) VALUES
    ('film.movie', 'movies'),
    ('tv.series', 'tvshows'), ('tv.season', 'tvshows'), ('tv.episode', 'tvshows'),
    ('personal.video', 'personal_videos'),
    ('creator.channel', 'creator_videos'), ('creator.upload', 'creator_videos'),
    ('music.release', 'music'), ('music.recording', 'music'),
    ('audio.book', 'audiobooks'),
    ('podcast.show', 'podcasts'), ('podcast.episode', 'podcasts'),
    ('book.volume', 'books'), ('comic.volume', 'comics'), ('photo.image', 'photos');

CREATE TABLE ferrex.catalog_items (
    library_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    kind text NOT NULL,
    family varchar(20) NOT NULL,
    title text NOT NULL CHECK (length(btrim(title)) > 0 AND octet_length(title) <= 1536),
    title_pinned boolean NOT NULL DEFAULT false,
    published_on date,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (library_id, id),
    FOREIGN KEY (library_id, family) REFERENCES ferrex.libraries(id, library_type) ON DELETE CASCADE,
    FOREIGN KEY (kind, family) REFERENCES ferrex.catalog_kinds(kind, family)
);
CREATE INDEX catalog_items_by_title ON ferrex.catalog_items(library_id, lower(title), id);

-- The inventory can hold an unclassified or temporarily unavailable resource.
-- Path is its current address. A move preserves its identity. Fingerprints
-- are evidence for reconciliation, never uniqueness or authority.
CREATE TABLE ferrex.catalog_assets (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    id uuid NOT NULL DEFAULT uuidv7(),
    root_path text NOT NULL CHECK (root_path <> ''),
    relative_path text NOT NULL CHECK (relative_path <> '' AND relative_path !~ '(^/|(^|/)[.][.]?(/|$))'),
    byte_len bigint NOT NULL CHECK (byte_len >= 0),
    modified_ns bigint NOT NULL,
    file_key text,
    media_type text,
    issue text,
    content text CHECK (content IN ('audio','video','audio_video','pages','text','image')),
    duration_ms bigint CHECK (duration_ms > 0),
    audio_codec text,
    video_codec text,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    available boolean NOT NULL DEFAULT true,
    missing_since timestamptz,
    PRIMARY KEY (library_id, id),
    UNIQUE (library_id, root_path, relative_path),
    CHECK (NOT available OR content IS NOT NULL),
    CHECK (duration_ms IS NULL OR content IN ('audio','video','audio_video'))
);
CREATE INDEX catalog_assets_by_file_key ON ferrex.catalog_assets(library_id, file_key)
    WHERE file_key IS NOT NULL;

CREATE TABLE ferrex.catalog_editions (
    library_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    item_id uuid NOT NULL,
    label text,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    PRIMARY KEY (library_id, id),
    UNIQUE (library_id, item_id, id),
    FOREIGN KEY (library_id, item_id) REFERENCES ferrex.catalog_items(library_id, id) ON DELETE CASCADE
);
CREATE TABLE ferrex.catalog_renditions (
    library_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    edition_id uuid NOT NULL,
    content text NOT NULL CHECK (content IN ('audio','video','audio_video','pages','text','image')),
    preference integer NOT NULL DEFAULT 0,
    PRIMARY KEY (library_id, id),
    FOREIGN KEY (library_id, edition_id) REFERENCES ferrex.catalog_editions(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_renditions_by_edition ON ferrex.catalog_renditions(library_id, edition_id, preference, id);

-- A rendition is an explicit claim about usable content. Keep unsupported
-- evidence in the asset inventory, never in an openable edition. The Rust
-- family registry and this predicate are compared exhaustively in tests.
CREATE FUNCTION ferrex.catalog_accepts(p_kind text, p_content text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT CASE p_kind
        WHEN 'film.movie' THEN p_content IN ('video','audio_video')
        WHEN 'tv.episode' THEN p_content IN ('video','audio_video')
        WHEN 'personal.video' THEN p_content IN ('video','audio_video')
        WHEN 'creator.upload' THEN p_content IN ('video','audio_video')
        WHEN 'music.recording' THEN p_content IN ('audio','audio_video')
        WHEN 'audio.book' THEN p_content = 'audio'
        WHEN 'podcast.episode' THEN p_content IN ('audio','audio_video')
        WHEN 'book.volume' THEN p_content IN ('pages','text')
        WHEN 'comic.volume' THEN p_content = 'pages'
        WHEN 'photo.image' THEN p_content = 'image'
        ELSE false
    END
$$;
CREATE FUNCTION ferrex.catalog_validate_rendition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (
        SELECT FROM ferrex.catalog_editions e
        JOIN ferrex.catalog_items i ON i.library_id=e.library_id AND i.id=e.item_id
        WHERE e.library_id=NEW.library_id AND e.id=NEW.edition_id
          AND ferrex.catalog_accepts(i.kind,NEW.content)
    ) THEN
        RAISE EXCEPTION 'invalid rendition content' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_validate_rendition BEFORE INSERT ON ferrex.catalog_renditions
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_validate_rendition();

CREATE TABLE ferrex.catalog_parts (
    library_id uuid NOT NULL,
    rendition_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    position integer NOT NULL CHECK (position >= 0),
    asset_id uuid NOT NULL,
    start_ms bigint,
    end_ms bigint,
    shared_ordinal integer CHECK (shared_ordinal >= 0),
    PRIMARY KEY (library_id, rendition_id, id),
    UNIQUE (library_id, rendition_id, position),
    FOREIGN KEY (library_id, rendition_id) REFERENCES ferrex.catalog_renditions(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id, asset_id) REFERENCES ferrex.catalog_assets(library_id,id) DEFERRABLE INITIALLY DEFERRED,
    CHECK ((start_ms IS NULL AND end_ms IS NULL)
        OR (start_ms IS NOT NULL AND end_ms IS NOT NULL AND start_ms >= 0
            AND start_ms < end_ms AND shared_ordinal IS NULL))
);
CREATE INDEX catalog_parts_by_asset ON ferrex.catalog_parts(library_id, asset_id);

CREATE TABLE ferrex.catalog_placements (
    library_id uuid NOT NULL,
    id uuid NOT NULL DEFAULT uuidv7(),
    parent_id uuid NOT NULL,
    child_id uuid NOT NULL,
    edition_id uuid,
    scheme text NOT NULL CHECK (length(btrim(scheme)) > 0 AND octet_length(scheme) <= 128),
    position integer NOT NULL CHECK (position >= 0),
    PRIMARY KEY (library_id, id),
    UNIQUE (library_id, parent_id, scheme, position) DEFERRABLE INITIALLY IMMEDIATE,
    FOREIGN KEY (library_id,parent_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id,child_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id,child_id,edition_id) REFERENCES ferrex.catalog_editions(library_id,item_id,id) ON DELETE CASCADE,
    CHECK (parent_id <> child_id)
);
CREATE INDEX catalog_placements_by_child ON ferrex.catalog_placements(library_id, child_id);

-- External keys are attributed to their source. A provider can point to more
-- than one local copy, with no change to either copy's primary key.
CREATE TABLE ferrex.catalog_aliases (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    provider text NOT NULL CHECK (octet_length(provider) BETWEEN 1 AND 128),
    entity text NOT NULL CHECK (octet_length(entity) BETWEEN 1 AND 128),
    external_id text NOT NULL CHECK (octet_length(external_id) BETWEEN 1 AND 512),
    provenance text NOT NULL,
    PRIMARY KEY (library_id, item_id, provider, entity, external_id),
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_aliases_for_lookup ON ferrex.catalog_aliases(library_id,provider,entity,external_id);
CREATE TABLE ferrex.catalog_credits (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    role text NOT NULL,
    position integer NOT NULL CHECK (position >= 0),
    credited_as text NOT NULL CHECK (octet_length(credited_as) BETWEEN 1 AND 1024),
    contributor_key text,
    PRIMARY KEY (library_id,item_id,role,position),
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

-- Always serve a normalized derivative, including for adjacent images. Keep
-- pins independent of the selected external source. The owning item revision
-- supplies a monotonic image key across removal and re-addition.
CREATE TABLE ferrex.catalog_artwork (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    slot text NOT NULL CHECK (slot IN ('cover','backdrop','thumbnail')),
    revision bigint NOT NULL CHECK (revision > 0),
    provenance text NOT NULL,
    pinned boolean NOT NULL DEFAULT false,
    fingerprint text NOT NULL,
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) BETWEEN 1 AND 8388608),
    width integer NOT NULL CHECK (width BETWEEN 1 AND 4096),
    height integer NOT NULL CHECK (height BETWEEN 1 AND 4096),
    PRIMARY KEY (library_id,item_id,slot),
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

-- Ordered children are distinct from file membership. Match type pairs
-- at the storage boundary too, so a malformed import cannot introduce cycles.
CREATE FUNCTION ferrex.catalog_validate_placement() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE parent_kind text; child_kind text;
BEGIN
    SELECT p.kind, c.kind INTO parent_kind, child_kind
      FROM ferrex.catalog_items p JOIN ferrex.catalog_items c ON c.library_id=p.library_id
     WHERE p.library_id=NEW.library_id AND p.id=NEW.parent_id AND c.id=NEW.child_id;
    IF NOT FOUND OR (parent_kind, child_kind) NOT IN (
        ('tv.series','tv.season'), ('tv.series','tv.episode'),
        ('tv.season','tv.episode'), ('music.release','music.recording'),
        ('creator.channel','creator.upload'), ('podcast.show','podcast.episode')
    ) THEN
        RAISE EXCEPTION 'invalid catalog placement' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_validate_placement BEFORE INSERT OR UPDATE ON ferrex.catalog_placements
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_validate_placement();

-- Serializing publication per library gives snapshot pages a stable cursor
-- and lets small incremental refreshes include removals. Store the most
-- recent change per identity rather than an unbounded log of duplicate edits.
CREATE TABLE ferrex.catalog_publications (
    library_id uuid PRIMARY KEY REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    revision bigint NOT NULL CHECK (revision > 0)
);
CREATE TABLE ferrex.catalog_changes (
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    item_id uuid NOT NULL,
    revision bigint NOT NULL,
    removed boolean NOT NULL,
    PRIMARY KEY (library_id, item_id),
    UNIQUE (library_id, revision)
);

CREATE FUNCTION ferrex.catalog_item_edited() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(OLD.library_id,OLD.id,OLD.kind) IS DISTINCT FROM
       ROW(NEW.library_id,NEW.id,NEW.kind) THEN
        RAISE EXCEPTION 'immutable catalog identity' USING ERRCODE='23514';
    END IF;
    NEW.revision := OLD.revision + 1;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_item_edited BEFORE UPDATE ON ferrex.catalog_items
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_item_edited();

-- Allocate one contiguous revision interval per library and statement.
-- Bulk imports touch each publication row once. Lock
-- libraries in the same order for operations spanning multiple audiences.
CREATE FUNCTION ferrex.catalog_publish_items() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    WITH heads AS (
        INSERT INTO ferrex.catalog_publications AS p(library_id,revision)
            SELECT s.library_id,count(*) FROM subjects s
              JOIN ferrex.libraries l ON l.id=s.library_id
             GROUP BY s.library_id ORDER BY s.library_id
        ON CONFLICT(library_id) DO UPDATE SET revision=p.revision+excluded.revision
        RETURNING library_id,revision
    )
    INSERT INTO ferrex.catalog_changes(library_id,item_id,revision,removed)
        SELECT s.library_id,s.id,
               h.revision+1-row_number() OVER(PARTITION BY s.library_id ORDER BY s.id DESC),
               TG_OP='DELETE'
          FROM subjects s JOIN heads h ON h.library_id=s.library_id
        ON CONFLICT(library_id,item_id) DO UPDATE SET revision=excluded.revision,removed=excluded.removed;
    RETURN NULL;
END $$;

CREATE TRIGGER catalog_publish_insert AFTER INSERT ON ferrex.catalog_items
    REFERENCING NEW TABLE AS subjects FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_items();
CREATE TRIGGER catalog_publish_update AFTER UPDATE ON ferrex.catalog_items
    REFERENCING NEW TABLE AS subjects FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_items();
CREATE TRIGGER catalog_publish_delete AFTER DELETE ON ferrex.catalog_items
    REFERENCING OLD TABLE AS subjects FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_items();

-- Ordering is part of the parent projection. Invalidate both parents when
-- moving a placement, and only one revision per parent in a batch reorder.
CREATE FUNCTION ferrex.catalog_publish_ordering() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' THEN
        UPDATE ferrex.catalog_items i SET title=i.title
         WHERE (library_id,id) IN (
             SELECT library_id,parent_id FROM affected
             UNION SELECT library_id,parent_id FROM prior
         );
    ELSE
        UPDATE ferrex.catalog_items i SET title=i.title
         WHERE (library_id,id) IN (SELECT library_id,parent_id FROM affected);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_placement_insert AFTER INSERT ON ferrex.catalog_placements
    REFERENCING NEW TABLE AS affected FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_ordering();
CREATE TRIGGER catalog_placement_delete AFTER DELETE ON ferrex.catalog_placements
    REFERENCING OLD TABLE AS affected FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_ordering();
CREATE TRIGGER catalog_placement_update AFTER UPDATE ON ferrex.catalog_placements
    REFERENCING OLD TABLE AS prior NEW TABLE AS affected FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_ordering();


-- An edition revision describes its addressable timeline or reading order.
-- Editing a cue or replacing a reference must invalidate old commands and
-- leases even when no title changed. Adding an alternative encode with the
-- same stable part IDs leaves the original edition's bookmarks usable.
CREATE FUNCTION ferrex.catalog_preserve_edition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(OLD.library_id, OLD.id, OLD.item_id) IS DISTINCT FROM
       ROW(NEW.library_id, NEW.id, NEW.item_id) OR NEW.revision < OLD.revision THEN
        RAISE EXCEPTION 'invalid edition change' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_preserve_edition BEFORE UPDATE ON ferrex.catalog_editions
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_preserve_edition();

CREATE FUNCTION ferrex.catalog_publish_edition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.catalog_items SET title=title
     WHERE library_id=OLD.library_id AND id=OLD.item_id;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_publish_edition AFTER UPDATE OR DELETE ON ferrex.catalog_editions
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_publish_edition();

CREATE FUNCTION ferrex.catalog_publish_rendition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND ROW(OLD.library_id,OLD.id,OLD.edition_id,OLD.content)
         IS DISTINCT FROM ROW(NEW.library_id,NEW.id,NEW.edition_id,NEW.content) THEN
        RAISE EXCEPTION 'invalid rendition change' USING ERRCODE='23514';
    END IF;
    UPDATE ferrex.catalog_editions SET revision=revision
     WHERE library_id=OLD.library_id AND id=OLD.edition_id;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_publish_rendition AFTER UPDATE OR DELETE ON ferrex.catalog_renditions
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_publish_rendition();

CREATE FUNCTION ferrex.catalog_publish_parts() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        -- A new rendition is first published with all of its initial parts.
        -- A later insertion into that rendition changes an existing order.
        WITH affected AS (
            SELECT DISTINCT library_id,rendition_id FROM parts
        ), edits AS (
            SELECT a.library_id,r.edition_id,bool_or(EXISTS (
                SELECT FROM ferrex.catalog_parts p
                 WHERE p.library_id=a.library_id AND p.rendition_id=a.rendition_id
                   AND NOT EXISTS (SELECT FROM parts n WHERE n.library_id=p.library_id
                            AND n.rendition_id=p.rendition_id AND n.id=p.id)
            )) AS revised
            FROM affected a JOIN ferrex.catalog_renditions r
              ON r.library_id=a.library_id AND r.id=a.rendition_id
            GROUP BY a.library_id,r.edition_id
        )
        UPDATE ferrex.catalog_editions e SET revision=e.revision+edits.revised::int
          FROM edits WHERE e.library_id=edits.library_id AND e.id=edits.edition_id;
    ELSE
        IF TG_OP='UPDATE' THEN
            IF EXISTS (SELECT library_id,rendition_id,id FROM prior
                       EXCEPT SELECT library_id,rendition_id,id FROM parts) THEN
                RAISE EXCEPTION 'immutable part identity' USING ERRCODE='23514';
            END IF;
        END IF;
        UPDATE ferrex.catalog_editions e SET revision=e.revision+1
         WHERE (library_id,id) IN (
            SELECT p.library_id,r.edition_id FROM parts p JOIN ferrex.catalog_renditions r
              ON r.library_id=p.library_id AND r.id=p.rendition_id
         );
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_parts_added AFTER INSERT ON ferrex.catalog_parts
    REFERENCING NEW TABLE AS parts FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_parts();
CREATE TRIGGER catalog_parts_removed AFTER DELETE ON ferrex.catalog_parts
    REFERENCING OLD TABLE AS parts FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_parts();
CREATE TRIGGER catalog_parts_edited AFTER UPDATE ON ferrex.catalog_parts
    REFERENCING OLD TABLE AS prior NEW TABLE AS parts FOR EACH STATEMENT EXECUTE FUNCTION ferrex.catalog_publish_parts();

-- One directory and one set of read projections. The specialized film and
-- series writers keep their existing IDs and watch ledgers. Read their live
-- rows without duplicating metadata or maintaining two copies of progress.
CREATE VIEW ferrex.catalog_directory AS
SELECT l.id AS library_id, l.library_type, l.name, l.enabled,
       coalesce(p.revision,0) + CASE WHEN l.library_type IN ('movies','tvshows')
           THEN s.sequence ELSE 0 END AS revision
  FROM ferrex.libraries l CROSS JOIN ferrex.catalog_index_state s
  LEFT JOIN ferrex.catalog_publications p ON p.library_id=l.id;

CREATE VIEW ferrex.catalog_entries AS
SELECT i.library_id,i.id,i.kind,i.title,i.revision,
       (i.kind IN ('tv.series','tv.season','music.release','creator.channel','podcast.show')
        OR EXISTS (
        SELECT 1 FROM ferrex.catalog_editions e
         JOIN ferrex.catalog_renditions r ON r.library_id=e.library_id AND r.edition_id=e.id
         JOIN ferrex.catalog_parts d ON d.library_id=r.library_id AND d.rendition_id=r.id
         JOIN ferrex.catalog_assets a ON a.library_id=d.library_id AND a.id=d.asset_id
         JOIN ferrex.libraries l ON l.id=a.library_id
        WHERE e.library_id=i.library_id AND e.item_id=i.id
        GROUP BY r.id HAVING bool_and(a.available AND a.content=r.content AND a.root_path=ANY(l.paths)))) AS available
  FROM ferrex.catalog_items i
UNION ALL
SELECT m.library_id,m.id,'film.movie',m.title,s.sequence,(f.is_available AND f.tombstoned_at IS NULL)
  FROM ferrex.movie_references m JOIN ferrex.media_files f
    ON f.library_id=m.library_id AND f.id=m.file_id AND f.media_type='movie' AND f.media_id=m.id
 CROSS JOIN ferrex.catalog_index_state s
UNION ALL
SELECT t.library_id,t.id,'tv.series',t.title,s.sequence,true
  FROM ferrex.series t CROSS JOIN ferrex.catalog_index_state s
UNION ALL
SELECT se.library_id,se.id,'tv.season',coalesce(nullif(sm.name,''),'Season ' || se.season_number),s.sequence,true
  FROM ferrex.season_references se JOIN ferrex.series t ON t.id=se.series_id AND t.library_id=se.library_id
  LEFT JOIN ferrex.season_metadata sm ON sm.season_id=se.id CROSS JOIN ferrex.catalog_index_state s
UNION ALL
SELECT t.library_id,e.id,'tv.episode',
       coalesce(nullif(em.name,''),'S' || e.season_number || ' E' || e.episode_number),s.sequence,
       (f.is_available AND f.tombstoned_at IS NULL) OR EXISTS (
           SELECT FROM ferrex.episode_file_memberships x JOIN ferrex.media_files a ON a.id=x.file_id
            WHERE x.episode_id=e.id AND a.library_id=t.library_id
              AND a.media_type='episode' AND a.is_available AND a.tombstoned_at IS NULL
       )
  FROM ferrex.episode_references e JOIN ferrex.series t ON t.id=e.series_id
  JOIN ferrex.season_references se ON se.id=e.season_id AND se.series_id=t.id AND se.library_id=t.library_id
  JOIN ferrex.media_files f ON f.library_id=t.library_id AND f.id=e.file_id AND f.media_type='episode'
  LEFT JOIN ferrex.episode_metadata em ON em.episode_id=e.id
 CROSS JOIN ferrex.catalog_index_state s
 WHERE f.media_id=e.id OR EXISTS (SELECT FROM ferrex.episode_file_memberships x
       WHERE x.file_id=f.id AND x.episode_id=e.id);

CREATE VIEW ferrex.catalog_orderings AS
SELECT library_id,id,parent_id,child_id,edition_id,scheme,position FROM ferrex.catalog_placements
UNION ALL
SELECT s.library_id,s.id,s.series_id,s.id,NULL::uuid,'season',s.season_number::integer
  FROM ferrex.season_references s JOIN ferrex.series t ON t.id=s.series_id AND t.library_id=s.library_id
UNION ALL
SELECT t.library_id,e.id,e.season_id,e.id,NULL::uuid,'episode',e.episode_number::integer
  FROM ferrex.episode_references e JOIN ferrex.series t ON t.id=e.series_id
  JOIN ferrex.season_references s ON s.id=e.season_id AND s.series_id=e.series_id AND s.library_id=t.library_id;

-- Catalog consumers never receive these source paths. A delivery lookup
-- checks the matching library, current revision and membership again.
CREATE VIEW ferrex.catalog_manifest_parts AS
SELECT e.library_id,e.item_id,e.id AS edition_id,e.revision AS manifest_revision,
       r.id AS rendition_id,r.preference,r.content,p.id AS part_id,p.position,
       p.start_ms,p.end_ms,p.shared_ordinal,a.id AS asset_id,
       a.revision AS asset_revision,a.duration_ms,
       (a.available AND a.content=r.content AND a.root_path=ANY(l.paths)) AS available,false AS film_file
  FROM ferrex.catalog_editions e
  JOIN ferrex.catalog_renditions r ON r.library_id=e.library_id AND r.edition_id=e.id
  JOIN ferrex.catalog_parts p ON p.library_id=r.library_id AND p.rendition_id=r.id
  JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=p.asset_id
  JOIN ferrex.libraries l ON l.id=a.library_id
UNION ALL
SELECT f.library_id,v.item_id,v.item_id,
       greatest(1,(extract(epoch FROM v.changed)*1000000)::bigint),
       f.id,v.preference,
       CASE WHEN nullif(f.technical_metadata->>'audio_codec','') IS NULL THEN 'video' ELSE 'audio_video' END,
       f.id,0,NULL::bigint,NULL::bigint,v.shared_ordinal,f.id,
       greatest(1,(extract(epoch FROM f.updated_at)*1000000)::bigint),
       CASE WHEN ferrex.catalog_index_number(f.technical_metadata->>'duration') BETWEEN 0.001 AND 1e10
            THEN round(ferrex.catalog_index_number(f.technical_metadata->>'duration')*1000)::bigint END,
       (f.is_available AND f.tombstoned_at IS NULL),true
FROM (
    SELECT m.library_id,m.id AS item_id,m.file_id,m.updated_at AS changed,0 AS preference,NULL::integer AS shared_ordinal
      FROM ferrex.movie_references m
      JOIN ferrex.media_files a ON a.id=m.file_id AND a.media_type='movie'
        AND a.library_id=m.library_id AND a.media_id=m.id
    UNION ALL
    SELECT t.library_id,e.id,member.file_id,e.updated_at,
           CASE WHEN member.file_id=e.file_id THEN 0 ELSE 1 END,
           CASE WHEN EXISTS (SELECT FROM ferrex.episode_file_memberships x
                            WHERE x.file_id=member.file_id AND x.episode_id<>e.id)
                  OR EXISTS (SELECT FROM ferrex.episode_references x
                            WHERE x.file_id=member.file_id AND x.id<>e.id)
                THEN coalesce(member.position,0) END
      FROM ferrex.episode_references e
      JOIN ferrex.series t ON t.id=e.series_id
      JOIN ferrex.season_references se ON se.id=e.season_id AND se.series_id=t.id AND se.library_id=t.library_id
      CROSS JOIN LATERAL (
           SELECT m.file_id,m.position FROM ferrex.episode_file_memberships m WHERE m.episode_id=e.id
           UNION ALL SELECT e.file_id,NULL::integer WHERE NOT EXISTS
                (SELECT 1 FROM ferrex.episode_file_memberships x WHERE x.episode_id=e.id AND x.file_id=e.file_id)
      ) member
      JOIN ferrex.media_files a ON a.id=member.file_id AND a.library_id=t.library_id
         AND a.media_type='episode' AND (a.media_id=e.id OR member.position IS NOT NULL)
) v JOIN ferrex.media_files f ON f.id=v.file_id AND f.library_id=v.library_id;

-- A bookmark has a location in an edition, not in a physical file. Existing
-- theatrical and episodic playback keeps the watch ledger as its authority.
CREATE TABLE ferrex.catalog_positions (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    edition_id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    manifest_revision bigint NOT NULL CHECK (manifest_revision > 0),
    location jsonb NOT NULL CHECK (jsonb_typeof(location)='object'
        AND location ? 'kind' AND location->>'kind' IN ('time','page','text')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id,library_id,item_id,edition_id),
    FOREIGN KEY (library_id,item_id,edition_id) REFERENCES ferrex.catalog_editions(library_id,item_id,id) ON DELETE CASCADE
);
CREATE TABLE ferrex.catalog_position_receipts (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    operation_id uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    request jsonb NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    PRIMARY KEY (account_id,operation_id)
);

-- A lease limits a plan's lifetime. A fresh account check and the exact
-- manifest, part and asset revisions are still required on each read.
CREATE TABLE ferrex.catalog_leases (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    policy_revision bigint NOT NULL,
    corpus_revision bigint NOT NULL,
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    edition_id uuid NOT NULL,
    rendition_id uuid NOT NULL,
    manifest_revision bigint NOT NULL,
    expires_at timestamptz NOT NULL,
    FOREIGN KEY(library_id,item_id,edition_id) REFERENCES ferrex.catalog_editions(library_id,item_id,id) ON DELETE CASCADE,
    FOREIGN KEY(library_id,rendition_id) REFERENCES ferrex.catalog_renditions(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_expired_leases ON ferrex.catalog_leases(account_id,expires_at);

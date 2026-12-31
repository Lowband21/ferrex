-- A recording may supply the release cover. A different recording on the
-- same release may display that cover, but must never supply it back. Keep
-- the normal per-item ACL, pin, revision and shared-picture foreign key.
CREATE FUNCTION ferrex.catalog_derive_cover(lib uuid, target uuid, source uuid, origin text)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    prior ferrex.catalog_artwork%ROWTYPE;
    selected ferrex.catalog_artwork%ROWTYPE;
    version bigint;
BEGIN
    SELECT * INTO prior FROM ferrex.catalog_artwork
     WHERE library_id=lib AND item_id=target AND slot='cover';
    IF FOUND AND (prior.pinned OR prior.provenance<>origin) THEN RETURN; END IF;
    SELECT * INTO selected FROM ferrex.catalog_artwork
     WHERE library_id=lib AND item_id=source AND slot='cover';
    IF prior.fingerprint IS NOT DISTINCT FROM selected.fingerprint THEN RETURN; END IF;

    -- Publish even when only a child's cover changed. A stale image URL
    -- must not start returning different bytes on replacement or re-add.
    UPDATE ferrex.catalog_items SET title=title WHERE library_id=lib AND id=target
        RETURNING revision INTO version;
    IF NOT FOUND THEN RETURN; END IF;
    IF selected.fingerprint IS NULL THEN
        DELETE FROM ferrex.catalog_artwork WHERE library_id=lib AND item_id=target
           AND slot='cover' AND provenance=origin AND NOT pinned;
    ELSE
        INSERT INTO ferrex.catalog_artwork AS a
            (library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height,picture)
        VALUES (lib,target,'cover',version,origin,selected.fingerprint,
                selected.jpeg,selected.width,selected.height,selected.picture)
        ON CONFLICT(library_id,item_id,slot) DO UPDATE
            SET revision=greatest(a.revision+1,excluded.revision),fingerprint=excluded.fingerprint,
                jpeg=excluded.jpeg,width=excluded.width,height=excluded.height,picture=excluded.picture
          WHERE NOT a.pinned AND a.provenance=origin;
    END IF;
END $$;

-- Use the existing resumable summary queue. A scan or Review operation
-- ranks the members once per dirty group, never once per song on an
-- artist's complete discography. Only local placements establish ownership.
CREATE FUNCTION ferrex.catalog_music_group_cover() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    lib uuid := NEW.library_id;
    subject uuid := NEW.item_id;
    category text;
    winner uuid;
    track uuid;
BEGIN
    SELECT kind INTO category FROM ferrex.catalog_items
     WHERE library_id=lib AND id=subject;
    IF category NOT IN ('music.release','music.artist') THEN RETURN NULL; END IF;

    SELECT p.child_id INTO winner
      FROM ferrex.catalog_placements p
      JOIN ferrex.catalog_artwork a ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
      LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=p.library_id AND r.item_id=p.child_id
     WHERE p.library_id=lib AND p.parent_id=subject AND p.local_sort IS NOT NULL
       AND CASE WHEN category='music.release' THEN p.scheme IN ('album','videos')
                ELSE p.scheme IN ('albums','songs','music_videos') END
       AND (a.provenance<>'local:album' OR a.pinned)
     ORDER BY r.preferred_at DESC NULLS LAST,
              CASE p.scheme WHEN 'albums' THEN 0 WHEN 'album' THEN 0 WHEN 'songs' THEN 1 ELSE 2 END,
              p.local_sort COLLATE "C",p.child_id
     LIMIT 1;
    PERFORM ferrex.catalog_derive_cover(lib,subject,winner,'local:member');
    IF category='music.release' THEN
        FOR track IN
            SELECT p.child_id FROM ferrex.catalog_placements p
              LEFT JOIN ferrex.catalog_artwork album
                ON album.library_id=p.library_id AND album.item_id=p.parent_id AND album.slot='cover'
              LEFT JOIN ferrex.catalog_artwork a
                ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
             WHERE p.library_id=lib AND p.parent_id=subject AND p.scheme IN ('album','videos')
               AND p.local_sort IS NOT NULL
               AND (a.item_id IS NULL OR (a.provenance='local:album' AND NOT a.pinned))
               AND a.fingerprint IS DISTINCT FROM album.fingerprint
        LOOP
            PERFORM ferrex.catalog_derive_cover(lib,track,subject,'local:album');
        END LOOP;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_music_group_cover AFTER UPDATE OF needs_summary ON ferrex.catalog_groups
    FOR EACH ROW WHEN (OLD.needs_summary AND NOT NEW.needs_summary)
    EXECUTE FUNCTION ferrex.catalog_music_group_cover();

-- Schedule only the affected groups when a direct cover changes, including
-- when a release receives a new winner during the preceding summary batch.
CREATE FUNCTION ferrex.catalog_music_cover_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    lib uuid := coalesce(NEW.library_id,OLD.library_id);
    subject uuid := coalesce(NEW.item_id,OLD.item_id);
BEGIN
    IF coalesce(NEW.slot,OLD.slot)<>'cover'
       OR coalesce(NEW.provenance,OLD.provenance)='local:album' THEN RETURN NULL; END IF;
    UPDATE ferrex.catalog_groups g SET needs_summary=true
      FROM ferrex.catalog_placements p JOIN ferrex.catalog_items i
        ON i.library_id=p.library_id AND i.id=p.parent_id
     WHERE p.library_id=lib AND p.child_id=subject AND p.local_sort IS NOT NULL
       AND i.kind IN ('music.artist','music.release')
       AND g.library_id=lib AND g.item_id=p.parent_id AND NOT g.needs_summary;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_music_cover_changed AFTER INSERT OR UPDATE OR DELETE ON ferrex.catalog_artwork
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_music_cover_changed();

CREATE FUNCTION ferrex.catalog_music_cover_placement() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    lib uuid := coalesce(NEW.library_id,OLD.library_id);
    parent uuid := coalesce(NEW.parent_id,OLD.parent_id);
BEGIN
    IF TG_OP='DELETE' AND OLD.scheme IN ('album','videos') THEN
        PERFORM ferrex.catalog_derive_cover(lib,OLD.child_id,NULL,'local:album');
    ELSE
        UPDATE ferrex.catalog_groups g SET needs_summary=true
          FROM ferrex.catalog_items i WHERE i.library_id=lib AND i.id=parent AND i.kind='music.artist'
           AND g.library_id=lib AND g.item_id=parent AND NOT g.needs_summary;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_music_cover_added AFTER INSERT ON ferrex.catalog_placements
    FOR EACH ROW WHEN (NEW.local_sort IS NOT NULL AND NEW.scheme IN ('albums','songs','music_videos'))
    EXECUTE FUNCTION ferrex.catalog_music_cover_placement();
CREATE TRIGGER catalog_music_cover_removed AFTER DELETE ON ferrex.catalog_placements
    FOR EACH ROW WHEN (OLD.local_sort IS NOT NULL AND OLD.scheme IN ('albums','songs','music_videos','album','videos'))
    EXECUTE FUNCTION ferrex.catalog_music_cover_placement();

-- Enqueue existing groups on their first normal scan. Deployment does no
-- collection walk, audio revalidation or image rewrite.
ALTER TABLE ferrex.catalog_scans ADD COLUMN covers_queued boolean NOT NULL DEFAULT false;
ALTER TABLE ferrex.catalog_scans ALTER COLUMN covers_queued SET DEFAULT true;
CREATE FUNCTION ferrex.catalog_queue_music_covers() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.catalog_groups g SET needs_summary=true
      FROM ferrex.catalog_items i
     WHERE g.library_id=NEW.library_id AND i.library_id=g.library_id AND i.id=g.item_id
       AND i.kind IN ('music.artist','music.release') AND NOT g.needs_summary;
    NEW.covers_queued := true;
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_queue_music_covers BEFORE UPDATE OF generation ON ferrex.catalog_scans
    FOR EACH ROW WHEN (NOT OLD.covers_queued) EXECUTE FUNCTION ferrex.catalog_queue_music_covers();

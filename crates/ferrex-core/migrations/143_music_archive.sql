-- Keep a single result per album, including a missed lookup's retry time.
-- The cache is private. Only an ordinary published artwork slot serves bytes.
CREATE TABLE ferrex.catalog_music_fronts (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    release_id uuid NOT NULL,
    picture text,
    width integer CHECK (width BETWEEN 1 AND 2048),
    height integer CHECK (height BETWEEN 1 AND 2048),
    retry_at timestamptz,
    PRIMARY KEY (library_id,item_id),
    CHECK ((picture IS NOT NULL AND width IS NOT NULL AND height IS NOT NULL AND retry_at IS NULL)
        OR (picture IS NULL AND width IS NULL AND height IS NULL AND retry_at IS NOT NULL)),
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id,picture) REFERENCES ferrex.catalog_pictures(library_id,fingerprint)
        DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX catalog_front_picture ON ferrex.catalog_music_fronts(library_id,picture)
    WHERE picture IS NOT NULL;

-- Retain a cached picture behind a local override or pin, just like a Review
-- image. Release it when its last album and published reference disappear.
CREATE OR REPLACE FUNCTION ferrex.catalog_release_picture() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_OP='UPDATE' AND OLD.picture IS NOT DISTINCT FROM NEW.picture THEN RETURN NULL; END IF;
    DELETE FROM ferrex.catalog_pictures
      WHERE library_id=OLD.library_id AND fingerprint=OLD.picture
        AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                         WHERE a.library_id=OLD.library_id AND a.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_proposed_pictures p
                         WHERE p.library_id=OLD.library_id AND p.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_provider_images i
                         WHERE i.library_id=OLD.library_id AND i.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_music_fronts f
                         WHERE f.library_id=OLD.library_id AND f.picture=OLD.picture);
    RETURN NULL;
END $body$;
CREATE TRIGGER catalog_front_unused AFTER DELETE OR UPDATE OF picture ON ferrex.catalog_music_fronts
    FOR EACH ROW WHEN (OLD.picture IS NOT NULL) EXECUTE FUNCTION ferrex.catalog_release_picture();

-- An album summary can contain the first of several IDs, including an ID
-- approved in Review. Require agreement with independently checked file tags
-- from every local member. A CUE track uses its source disc's tags.
CREATE FUNCTION ferrex.catalog_tagged_release(lib uuid, subject uuid)
RETURNS uuid LANGUAGE sql STABLE AS $$
    WITH tag AS (
        SELECT min(external_id) AS mbid FROM ferrex.catalog_aliases
         WHERE library_id=lib AND item_id=subject AND provider='musicbrainz'
           AND entity='release'
        HAVING count(*)=1 AND bool_and(provenance='tags')
    )
    SELECT CASE WHEN tag.mbid ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
                     AND tag.mbid<>'00000000-0000-0000-0000-000000000000'
                THEN tag.mbid::uuid END
      FROM tag
      JOIN ferrex.catalog_placements p ON p.library_id=lib AND p.parent_id=subject
        AND p.local_sort IS NOT NULL AND p.scheme IN ('album','videos')
      LEFT JOIN ferrex.catalog_cue_tracks c ON c.library_id=lib AND c.item_id=p.child_id AND c.active
      LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=lib AND b.item_id=coalesce(c.source_id,p.child_id)
      LEFT JOIN ferrex.catalog_assets a ON a.library_id=lib AND a.id=b.asset_id
      LEFT JOIN ferrex.catalog_aliases t ON t.library_id=lib AND t.item_id=p.child_id
        AND t.provider='musicbrainz' AND t.entity='release'
     GROUP BY tag.mbid
    HAVING bool_and((t.provenance='tags' AND t.external_id=tag.mbid AND a.probe_notes->>'exact_release'='true'
                     AND a.probe_notes#>>'{music,release_id}'=tag.mbid) IS TRUE)
       AND bool_or(a.available AND a.missing_since IS NULL)
$$;

-- The scanner queries this only after local publication, and checks the
-- same conditions again before each request and before committing a result.
CREATE VIEW ferrex.catalog_music_cover_candidates AS
SELECT i.library_id, i.id AS album_id, s.generation, id.release_id, (f.picture IS NOT NULL) AS cached
  FROM ferrex.catalog_items i
  JOIN ferrex.libraries l ON l.id=i.library_id AND l.enabled AND l.library_type='music'
  JOIN ferrex.catalog_scans s ON s.library_id=l.id AND s.completed_at IS NOT NULL
  JOIN ferrex.catalog_groups g ON g.library_id=i.library_id AND g.item_id=i.id AND NOT g.needs_summary
  JOIN LATERAL (SELECT ferrex.catalog_tagged_release(i.library_id,i.id) AS release_id OFFSET 0) id
    ON id.release_id IS NOT NULL
  LEFT JOIN ferrex.catalog_music_fronts f ON f.library_id=i.library_id AND f.item_id=i.id AND f.release_id=id.release_id
 WHERE i.kind='music.release'
   AND (f.retry_at IS NULL OR f.retry_at<=now())
   AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                    WHERE a.library_id=i.library_id AND a.item_id=i.id AND a.slot='cover')
   AND NOT EXISTS (
       SELECT FROM ferrex.catalog_placements p
         JOIN ferrex.catalog_artwork a ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
        WHERE p.library_id=i.library_id AND p.parent_id=i.id AND p.local_sort IS NOT NULL
          AND p.scheme IN ('album','videos') AND (a.pinned OR a.provenance<>'local:album'))
   AND EXISTS (
       SELECT FROM ferrex.catalog_placements p
         LEFT JOIN ferrex.catalog_cue_tracks c ON c.library_id=p.library_id AND c.item_id=p.child_id AND c.active
         JOIN ferrex.catalog_local_bindings b ON b.library_id=p.library_id AND b.item_id=coalesce(c.source_id,p.child_id)
         JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
        WHERE p.library_id=i.library_id AND p.parent_id=i.id AND p.local_sort IS NOT NULL
          AND p.scheme IN ('album','videos') AND a.available AND a.seen_generation=s.generation);

-- Manual edits can update just the affected release and artists in their
-- own transaction. Leave outstanding summary work for the scanner.
CREATE FUNCTION ferrex.catalog_refresh_music_cover(lib uuid, subject uuid, use_cache boolean DEFAULT false)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    category text;
    winner uuid;
    track uuid;
    front ferrex.catalog_music_fronts%ROWTYPE;
    version bigint;
BEGIN
    SELECT kind INTO category FROM ferrex.catalog_items
     WHERE library_id=lib AND id=subject AND kind IN ('music.release','music.artist') FOR UPDATE;
    IF NOT FOUND THEN RETURN; END IF;

    SELECT p.child_id INTO winner
      FROM ferrex.catalog_placements p
      JOIN ferrex.catalog_artwork a ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
      LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=p.library_id AND r.item_id=p.child_id
     WHERE p.library_id=lib AND p.parent_id=subject AND p.local_sort IS NOT NULL
       AND CASE WHEN category='music.release' THEN p.scheme IN ('album','videos')
                ELSE p.scheme IN ('albums','songs','music_videos') END
       AND (a.provenance<>'local:album' OR a.pinned)
     ORDER BY a.pinned DESC, (a.provenance='musicbrainz:front'),
              r.preferred_at DESC NULLS LAST,
              CASE p.scheme WHEN 'albums' THEN 0 WHEN 'album' THEN 0 WHEN 'songs' THEN 1 ELSE 2 END,
              p.local_sort COLLATE "C",p.child_id
     LIMIT 1;

    IF category='music.release' THEN
        -- A local winner always displaces a downloaded front. A change of
        -- release invalidates it even when further downloads are disabled.
        DELETE FROM ferrex.catalog_artwork a
         WHERE a.library_id=lib AND a.item_id=subject AND a.slot='cover'
           AND NOT a.pinned AND a.provenance='musicbrainz:front'
           AND (winner IS NOT NULL OR NOT EXISTS (
               SELECT FROM ferrex.catalog_music_fronts f
                WHERE f.library_id=lib AND f.item_id=subject AND f.picture=a.picture
                  AND f.release_id=ferrex.catalog_tagged_release(lib,subject)));
        IF FOUND AND winner IS NULL THEN
            UPDATE ferrex.catalog_items SET title=title WHERE library_id=lib AND id=subject;
        END IF;
    END IF;
    PERFORM ferrex.catalog_derive_cover(lib,subject,winner,'local:member');
    IF category='music.release' THEN
        IF use_cache AND winner IS NULL AND NOT EXISTS (
            SELECT FROM ferrex.catalog_artwork WHERE library_id=lib AND item_id=subject AND slot='cover'
        ) THEN
            SELECT * INTO front FROM ferrex.catalog_music_fronts
             WHERE library_id=lib AND item_id=subject AND picture IS NOT NULL
               AND release_id=ferrex.catalog_tagged_release(lib,subject);
            IF FOUND THEN
                UPDATE ferrex.catalog_items SET title=title WHERE library_id=lib AND id=subject
                    RETURNING revision INTO version;
                INSERT INTO ferrex.catalog_artwork
                    (library_id,item_id,slot,revision,provenance,pinned,fingerprint,width,height,picture)
                VALUES (lib,subject,'cover',version,'musicbrainz:front',false,
                        front.picture,front.width,front.height,front.picture)
                ON CONFLICT DO NOTHING;
            END IF;
        END IF;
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
END $$;

CREATE OR REPLACE FUNCTION ferrex.catalog_music_group_cover() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM ferrex.catalog_refresh_music_cover(NEW.library_id,NEW.item_id);
    RETURN NULL;
END $$;

-- No connection is held while waiting for the service. Fence the result
-- against another walk, a changed selection and an intervening local edit.
CREATE FUNCTION ferrex.catalog_apply_music_front(
    lib uuid, walk bigint, subject uuid, mbid uuid,
    fingerprint text, jpeg bytea, w integer, h integer, retry_seconds integer
) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    artist uuid;
    cached boolean;
BEGIN
    PERFORM 1 FROM ferrex.catalog_scans s JOIN ferrex.libraries l ON l.id=s.library_id
      JOIN ferrex.catalog_items i ON i.library_id=l.id AND i.id=subject
     WHERE s.library_id=lib AND s.generation=walk AND s.completed_at IS NOT NULL AND l.enabled
     FOR SHARE OF s,l FOR UPDATE OF i;
    IF NOT FOUND THEN RETURN false; END IF;
    SELECT c.cached INTO cached FROM ferrex.catalog_music_cover_candidates c
     WHERE c.library_id=lib AND c.generation=walk AND c.album_id=subject AND c.release_id=mbid;
    IF NOT FOUND THEN RETURN false; END IF;

    IF NOT cached THEN
        IF fingerprint IS NOT NULL THEN
            INSERT INTO ferrex.catalog_pictures(library_id,fingerprint,jpeg)
            VALUES(lib,fingerprint,jpeg) ON CONFLICT DO NOTHING;
        ELSIF retry_seconds IS NULL THEN
            RETURN false;
        END IF;
        INSERT INTO ferrex.catalog_music_fronts(library_id,item_id,release_id,picture,width,height,retry_at)
        VALUES(lib,subject,mbid,fingerprint,w,h,clock_timestamp()+retry_seconds*interval '1 second')
        ON CONFLICT(library_id,item_id) DO UPDATE SET
            release_id=excluded.release_id,picture=excluded.picture,
            width=excluded.width,height=excluded.height,retry_at=excluded.retry_at;
        IF fingerprint IS NULL THEN RETURN false; END IF;
    END IF;
    PERFORM ferrex.catalog_refresh_music_cover(lib,subject,true);
    FOR artist IN
        SELECT p.parent_id FROM ferrex.catalog_placements p
         WHERE p.library_id=lib AND p.child_id=subject AND p.scheme='albums' AND p.local_sort IS NOT NULL
         ORDER BY p.parent_id
    LOOP
        PERFORM ferrex.catalog_refresh_music_cover(lib,artist);
    END LOOP;
    RETURN true;
END $$;

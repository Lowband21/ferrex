ALTER TABLE ferrex.libraries ADD COLUMN music_lookup boolean NOT NULL DEFAULT false;
-- Only a completed, opted-in walk can release work to the background reader.
ALTER TABLE ferrex.catalog_scans ADD COLUMN music_generation bigint,
    ADD COLUMN music_after uuid;

-- Re-enabling a library must never resurrect an in-flight request from
-- before the opt-out. Only another successful walk can resume the queue.
CREATE FUNCTION ferrex.catalog_stop_music_lookup() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.catalog_scans SET music_generation=NULL WHERE library_id=NEW.id;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_stop_music_lookup AFTER UPDATE OF music_lookup,enabled,paths ON ferrex.libraries
    FOR EACH ROW WHEN (OLD.music_lookup AND (NOT NEW.music_lookup OR NOT NEW.enabled OR NEW.paths IS DISTINCT FROM OLD.paths))
    EXECUTE FUNCTION ferrex.catalog_stop_music_lookup();

-- One durable cache entry and one Review revision per local album. A retry
-- keeps a partial comparison, but no provider metadata is visible until a
-- complete release is selected. The scan never waits for a remote request.
CREATE TABLE ferrex.catalog_music_matches (
    library_id uuid NOT NULL,
    album_id uuid NOT NULL,
    generation bigint NOT NULL,
    album_revision bigint NOT NULL,
    revision bigint NOT NULL DEFAULT 1,
    evidence bytea NOT NULL,
    comparison jsonb NOT NULL,
    choices jsonb NOT NULL,
    chosen uuid,
    skipped boolean NOT NULL DEFAULT false,
    reviewed boolean NOT NULL DEFAULT false,
    retry_at timestamptz,
    failures integer NOT NULL DEFAULT 0,
    PRIMARY KEY (library_id,album_id),
    FOREIGN KEY (library_id,album_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE,
    CHECK (chosen IS NULL OR (NOT skipped AND choices ? chosen::text)),
    CHECK (retry_at IS NULL OR (chosen IS NULL AND NOT skipped))
);

-- Local comparison uses the effective credits and the original embedded
-- album/artist independently. Only the latter can supply a search string.
CREATE VIEW ferrex.catalog_music_members AS
SELECT p.library_id,p.parent_id AS album_id,p.child_id,i.title,i.title_pinned,
       i.revision AS item_revision,r.revision AS source_revision,r.correction,
       a.id AS asset_id,a.revision AS asset_revision,a.seen_generation,
       a.available AND a.missing_since IS NULL AND (a.issue IS NULL OR a.issue='invalid_artwork') AS ready,
       (a.embedded_title IS NOT NULL OR c.item_id IS NOT NULL) AS titled,
       a.probe_notes->>'exact_release' AS exact_release,
       a.probe_notes->'music' AS embedded,
       (n.notes->'music')-'cue_tracks' AS tags,
       b.metadata_key
  FROM ferrex.catalog_placements p
  JOIN ferrex.catalog_items i ON i.library_id=p.library_id AND i.id=p.child_id
  LEFT JOIN ferrex.catalog_cue_tracks c ON c.library_id=p.library_id AND c.item_id=i.id AND c.active
  LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=p.library_id AND b.item_id=coalesce(c.source_id,i.id)
  LEFT JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=b.asset_id
  LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=p.library_id AND r.item_id=b.item_id
  LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=p.library_id AND n.item_id=i.id
 WHERE p.scheme='album' AND p.local_sort IS NOT NULL;

-- Ignore publication-only revisions (e.g. an inherited image) when
-- reusing a decision. Include them when fencing an in-flight request.
CREATE FUNCTION ferrex.catalog_music_evidence(lib uuid, subject uuid, check_revision boolean)
RETURNS bytea LANGUAGE sql STABLE AS $$
    SELECT sha256(convert_to(jsonb_agg(jsonb_build_array(
            child_id,asset_id,asset_revision,metadata_key,title,title_pinned,titled,
            ready,exact_release,embedded->>'release_id',correction-'prefer_cover',
            CASE WHEN check_revision THEN source_revision END,
            CASE WHEN check_revision THEN item_revision END)
            ORDER BY child_id)::text,'UTF8'))
      FROM ferrex.catalog_music_members WHERE library_id=lib AND album_id=subject
$$;

CREATE VIEW ferrex.catalog_music_work AS
SELECT l.id AS library_id,i.id AS album_id,i.revision AS album_revision,
       s.generation,coalesce(m.revision,0) AS revision,m.retry_at
  FROM ferrex.libraries l
  JOIN ferrex.catalog_scans s ON s.library_id=l.id AND s.completed_at IS NOT NULL
    AND s.music_generation=s.generation
  JOIN ferrex.catalog_items i ON i.library_id=l.id AND i.kind='music.release'
  JOIN ferrex.catalog_groups g ON g.library_id=l.id AND g.item_id=i.id AND NOT g.needs_summary
  LEFT JOIN ferrex.catalog_music_matches m ON m.library_id=l.id AND m.album_id=i.id
 WHERE l.enabled AND l.music_lookup AND l.private_owner_id IS NULL AND l.library_type='music'
   AND (s.music_after IS NULL OR i.id>s.music_after OR m.retry_at<=now())
   AND (m.generation IS DISTINCT FROM s.generation OR m.retry_at<=now())
   AND EXISTS (SELECT FROM ferrex.catalog_music_members t WHERE t.library_id=l.id
               AND t.album_id=i.id AND (t.seen_generation=s.generation OR m.album_id IS NOT NULL));

-- Keep the provider additions separate from file tags, group keys, aliases,
-- Review corrections and all playback references. A changed source cannot
-- continue to lend its match to the new album.
CREATE VIEW ferrex.catalog_music_current AS
SELECT m.* FROM ferrex.catalog_music_matches m
 WHERE m.evidence=ferrex.catalog_music_evidence(m.library_id,m.album_id,false);

CREATE VIEW ferrex.catalog_music_review AS
SELECT m.* FROM ferrex.catalog_music_current m
  JOIN ferrex.catalog_scans s ON s.library_id=m.library_id AND s.generation=m.generation
  JOIN ferrex.catalog_items i ON i.library_id=m.library_id AND i.id=m.album_id AND i.revision=m.album_revision
  JOIN ferrex.libraries l ON l.id=m.library_id
 WHERE l.enabled AND l.library_type='music' AND l.private_owner_id IS NULL
   AND s.completed_at IS NOT NULL;

CREATE VIEW ferrex.catalog_display_notes AS
SELECT n.library_id,n.item_id,
       CASE WHEN extra.tags IS NULL THEN n.notes
            ELSE jsonb_set(n.notes,'{music}',(n.notes->'music') || extra.tags) END AS notes
  FROM ferrex.catalog_media_notes n
  LEFT JOIN LATERAL (
      SELECT m.choices->m.chosen::text->n.item_id::text AS tags
        FROM (
             SELECT n.item_id AS album_id UNION ALL
             SELECT p.parent_id FROM ferrex.catalog_placements p
              WHERE p.library_id=n.library_id AND p.child_id=n.item_id
                AND p.scheme='album' AND p.local_sort IS NOT NULL) own
        JOIN ferrex.catalog_music_current m ON m.library_id=n.library_id
         AND m.album_id=own.album_id AND m.chosen IS NOT NULL
       LIMIT 1
  ) extra ON n.notes ? 'music';

-- Keep migration 143's unanimous tag check independent of metadata lookup.
-- The old view binds to the original function by OID, so preserve that
-- entry point for both the candidate reader and the commit-time recheck.
CREATE FUNCTION ferrex.catalog_file_release(lib uuid, subject uuid)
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

CREATE OR REPLACE FUNCTION ferrex.catalog_tagged_release(lib uuid, subject uuid)
RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT coalesce(ferrex.catalog_file_release(lib,subject), (
        SELECT m.chosen FROM ferrex.catalog_music_current m
          JOIN ferrex.libraries l ON l.id=m.library_id AND l.enabled AND l.music_lookup
         WHERE m.library_id=lib AND m.album_id=subject AND m.chosen IS NOT NULL
           -- Never use the new branch to bypass a failed tag check.
           AND NOT EXISTS (
               SELECT FROM ferrex.catalog_music_members t WHERE t.library_id=lib
                 AND t.album_id=subject AND (t.exact_release IS NOT NULL OR t.embedded->>'release_id' IS NOT NULL))
           AND NOT EXISTS (
               SELECT FROM ferrex.catalog_aliases a WHERE a.library_id=lib
                 AND a.item_id=subject AND a.provider='musicbrainz' AND a.entity='release')
    ))
$$;

-- Publish the changed projection through normal catalog invalidations,
-- including inherited artwork. No asset, edition, placement or alias moves.
CREATE FUNCTION ferrex.catalog_publish_music_match(lib uuid, subject uuid)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE artist uuid;
BEGIN
    UPDATE ferrex.catalog_items i SET title=title
     WHERE i.library_id=lib AND (i.id=subject OR i.id IN (
         SELECT p.child_id FROM ferrex.catalog_placements p
          WHERE p.library_id=lib AND p.parent_id=subject AND p.scheme='album' AND p.local_sort IS NOT NULL));
    PERFORM ferrex.catalog_refresh_music_cover(lib,subject);
    FOR artist IN
        SELECT parent_id FROM ferrex.catalog_placements WHERE library_id=lib
         AND child_id=subject AND scheme='albums' AND local_sort IS NOT NULL ORDER BY parent_id
    LOOP
        PERFORM ferrex.catalog_refresh_music_cover(lib,artist);
    END LOOP;
END $$;

-- Publishing a cover advances the album revision. Keep the comparison
-- available for undo while invalidating any page from before that edit.
-- The evidence check still rejects changed tags or membership.
CREATE FUNCTION ferrex.catalog_revise_music_match() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE ferrex.catalog_music_matches SET album_revision=NEW.revision,revision=revision+1
     WHERE library_id=NEW.library_id AND album_id=NEW.id AND album_revision=OLD.revision;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_revise_music_match AFTER UPDATE ON ferrex.catalog_items
    FOR EACH ROW WHEN (NEW.kind='music.release')
    EXECUTE FUNCTION ferrex.catalog_revise_music_match();

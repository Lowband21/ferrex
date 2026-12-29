-- Extra evidence belongs to a library-qualified catalog item. External
-- IDs are aliases, never permission to attach a file from another library.
ALTER TABLE ferrex.catalog_assets ADD COLUMN probe_notes jsonb NOT NULL DEFAULT '{}';
CREATE TABLE ferrex.catalog_media_notes (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    notes jsonb NOT NULL CHECK (jsonb_typeof(notes) = 'object'),
    search_text text NOT NULL,
    link_key text,
    verified_timeline boolean NOT NULL DEFAULT false,
    PRIMARY KEY(library_id,item_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_media_notes_links ON ferrex.catalog_media_notes(library_id,link_key)
    WHERE link_key IS NOT NULL;
CREATE INDEX catalog_media_notes_search ON ferrex.catalog_media_notes USING gin
    (to_tsvector('simple', search_text));

-- Release and series identities remain stable if their track list or
-- presentation order is edited. The key contains no filesystem path.
CREATE TABLE ferrex.catalog_groups (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    group_key text NOT NULL CHECK (length(group_key)=64),
    needs_summary boolean NOT NULL DEFAULT false,
    folder_depth smallint CHECK (folder_depth BETWEEN 0 AND 128),
    PRIMARY KEY(library_id,group_key),
    UNIQUE(library_id,item_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

CREATE INDEX catalog_pending_summaries ON ferrex.catalog_groups(library_id,item_id)
    WHERE needs_summary;

-- A NULL sort value denotes a human-authored placement. The importer only
-- updates its own occurrences. Reordering keeps the existing occurrence IDs.
ALTER TABLE ferrex.catalog_placements ADD COLUMN local_sort text;
CREATE UNIQUE INDEX catalog_local_placement ON ferrex.catalog_placements(library_id,parent_id,scheme,child_id)
    WHERE local_sort IS NOT NULL;

INSERT INTO ferrex.catalog_kinds(kind,family)
    VALUES ('music.artist','music'),('music.genre','music'),('music.folder','music');

CREATE OR REPLACE FUNCTION ferrex.catalog_validate_placement() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE parent_kind text; child_kind text; parent_family text;
BEGIN
    SELECT p.kind,c.kind,p.family INTO parent_kind,child_kind,parent_family
      FROM ferrex.catalog_items p JOIN ferrex.catalog_items c ON c.library_id=p.library_id
     WHERE p.library_id=NEW.library_id AND p.id=NEW.parent_id AND c.id=NEW.child_id;
    IF NOT FOUND OR ((parent_kind,child_kind) NOT IN (
        ('tv.series','tv.season'), ('tv.series','tv.episode'),
        ('tv.season','tv.episode'), ('music.release','music.recording'),
        ('music.artist','music.release'), ('music.artist','music.recording'),
        ('music.genre','music.release'), ('music.genre','music.recording'),
        ('music.folder','music.folder'), ('music.folder','music.recording'),
        ('creator.channel','creator.upload'), ('podcast.show','podcast.episode')
    ) AND NOT (parent_kind='tv.series' AND child_kind='film.movie'
          AND parent_family='mixed_video'
          AND NEW.scheme IN ('story','release','broadcast','disc','chronological','extras'))) THEN
        RAISE EXCEPTION 'invalid catalog placement' USING ERRCODE = '23514';
    END IF;
    IF child_kind='music.folder' AND (NEW.scheme<>'folders' OR NOT EXISTS (
        SELECT FROM ferrex.catalog_groups p JOIN ferrex.catalog_groups c
          ON c.library_id=p.library_id AND c.folder_depth=p.folder_depth+1
         WHERE p.library_id=NEW.library_id AND p.item_id=NEW.parent_id AND c.item_id=NEW.child_id))
    THEN
        RAISE EXCEPTION 'invalid folder ancestry' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;

-- Serialize membership changes against the parent. The existing deferred
-- uniqueness check on positions permits the entire reorder in one statement.
CREATE FUNCTION ferrex.catalog_order_child(
    lib uuid, parent uuid, child uuid, ordering text, sort_value text
) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE slot integer;
BEGIN
    PERFORM 1 FROM ferrex.catalog_items WHERE library_id=lib AND id=parent FOR UPDATE;
    IF EXISTS (SELECT 1 FROM ferrex.catalog_placements
                WHERE library_id=lib AND parent_id=parent AND scheme=ordering
                  AND (local_sort IS NULL OR (child_id=child AND local_sort=sort_value))) THEN
        RETURN false;
    END IF;
    SELECT coalesce(max(position),-1)+1 INTO slot FROM ferrex.catalog_placements
     WHERE library_id=lib AND parent_id=parent AND scheme=ordering;
    INSERT INTO ferrex.catalog_placements(library_id,parent_id,child_id,scheme,position,local_sort)
        VALUES (lib,parent,child,ordering,slot,sort_value)
        ON CONFLICT (library_id,parent_id,scheme,child_id) WHERE local_sort IS NOT NULL
        DO UPDATE SET local_sort=excluded.local_sort;
    -- Performers and genres may have tens of thousands of recordings.
    -- Rank those filtered lists on read instead of rewriting every row on insert.
    IF ordering IN ('albums','songs','music_videos','folders') THEN
        RETURN true;
    END IF;
    WITH ranked AS (
        SELECT id,(row_number() OVER (ORDER BY local_sort COLLATE "C", child_id)-1)::integer AS n
          FROM ferrex.catalog_placements
         WHERE library_id=lib AND parent_id=parent AND scheme=ordering
    )
    UPDATE ferrex.catalog_placements p SET position=r.n FROM ranked r
     WHERE p.library_id=lib AND p.id=r.id AND p.position<>r.n;
    RETURN true;
END $$;

-- The scanner supplies display names and opaque keys for prefixes of an
-- already approved path. No client-supplied path participates in browsing.
CREATE FUNCTION ferrex.catalog_music_folder(lib uuid, prefixes jsonb) RETURNS uuid
LANGUAGE plpgsql AS $$
DECLARE part jsonb; depth integer := 0; current_id uuid; parent uuid;
BEGIN
    FOR part IN SELECT value FROM jsonb_array_elements(prefixes) LOOP
        SELECT item_id INTO current_id FROM ferrex.catalog_groups
         WHERE library_id=lib AND group_key=part->>0;
        IF current_id IS NULL THEN
            current_id := gen_random_uuid();
            INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title)
                VALUES(lib,current_id,'music.folder','music',part->>1);
            INSERT INTO ferrex.catalog_groups(library_id,item_id,group_key,folder_depth)
                VALUES(lib,current_id,part->>0,depth);
            IF parent IS NOT NULL THEN
                PERFORM ferrex.catalog_order_child(lib,parent,current_id,'folders',lower(part->>1));
            END IF;
        END IF;
        parent := current_id;
        depth := depth+1;
    END LOOP;
    RETURN parent;
END $$;

CREATE OR REPLACE VIEW ferrex.catalog_entries AS
SELECT i.library_id,i.id,i.kind,i.title,i.revision,
       (i.kind IN ('tv.series','tv.season','music.release','music.artist','music.genre','music.folder','creator.channel','podcast.show')
        OR EXISTS (
        SELECT 1 FROM ferrex.catalog_editions e
         JOIN ferrex.catalog_renditions r ON r.library_id=e.library_id AND r.edition_id=e.id
         JOIN ferrex.catalog_parts d ON d.library_id=r.library_id AND d.rendition_id=r.id
         JOIN ferrex.catalog_assets a ON a.library_id=d.library_id AND a.id=d.asset_id
         JOIN ferrex.libraries l ON l.id=a.library_id
        WHERE e.library_id=i.library_id AND e.item_id=i.id
        GROUP BY r.id HAVING bool_and(a.available AND a.content=r.content AND a.root_path=ANY(l.paths)))) AS available
  FROM ferrex.catalog_items i
 WHERE NOT EXISTS (SELECT FROM ferrex.catalog_groups g WHERE g.library_id=i.library_id AND g.item_id=i.id)
    OR EXISTS (SELECT FROM ferrex.catalog_placements p WHERE p.library_id=i.library_id AND p.parent_id=i.id)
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

CREATE OR REPLACE VIEW ferrex.catalog_orderings AS
SELECT library_id,id,parent_id,child_id,edition_id,scheme,position FROM ferrex.catalog_placements
 WHERE local_sort IS NULL OR scheme NOT IN ('albums','songs','music_videos','folders')
UNION ALL
SELECT library_id,id,parent_id,child_id,edition_id,scheme,
       (row_number() OVER (PARTITION BY library_id,parent_id,scheme
                           ORDER BY local_sort COLLATE "C",child_id)-1)::integer
  FROM ferrex.catalog_placements
 WHERE local_sort IS NOT NULL AND scheme IN ('albums','songs','music_videos','folders')
UNION ALL
SELECT s.library_id,s.id,s.series_id,s.id,NULL::uuid,'season',s.season_number::integer
  FROM ferrex.season_references s JOIN ferrex.series t ON t.id=s.series_id AND t.library_id=s.library_id
UNION ALL
SELECT t.library_id,e.id,e.season_id,e.id,NULL::uuid,'episode',e.episode_number::integer
  FROM ferrex.episode_references e JOIN ferrex.series t ON t.id=e.series_id
  JOIN ferrex.season_references s ON s.id=e.season_id AND s.series_id=e.series_id AND s.library_id=t.library_id;

-- A franchise gathers works in an optional viewing order. It never
-- owns seasons or changes the IDs and clocks of their episodes.
INSERT INTO ferrex.catalog_kinds(kind,family) VALUES ('tv.franchise','mixed_video');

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
    ) AND NOT ((parent_kind='tv.series' AND child_kind='film.movie'
              OR parent_kind='tv.franchise' AND child_kind IN ('film.movie','tv.episode'))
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

CREATE OR REPLACE VIEW ferrex.catalog_entries AS
    SELECT e.library_id,e.id,e.kind,e.title,e.revision,
           (e.kind='tv.franchise' OR e.available) AS available
      FROM ferrex.catalog_all_entries e
     WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                        WHERE s.library_id=e.library_id AND s.item_id=e.id);

ALTER TABLE ferrex.catalog_viewers ADD COLUMN order_chosen_at timestamptz;

-- One physical binding owns a stable, reversible set of logical episodes.
-- Suppressing a combined rendition (or withdrawing an obsolete subdivision)
-- must suppress its manifests too. Retain the original positions and pins.
CREATE TABLE ferrex.catalog_episode_slices (
    library_id uuid NOT NULL,
    source_id uuid NOT NULL,
    slice_key text NOT NULL CHECK (length(slice_key) BETWEEN 1 AND 128),
    item_id uuid NOT NULL,
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (library_id, source_id, slice_key),
    UNIQUE (library_id, item_id),
    CHECK (source_id <> item_id),
    FOREIGN KEY (library_id,source_id) REFERENCES ferrex.catalog_items (library_id,id) ON DELETE CASCADE,
    FOREIGN KEY (library_id,item_id) REFERENCES ferrex.catalog_items (library_id,id) ON DELETE CASCADE
);

CREATE VIEW ferrex.catalog_inactive_ranges AS
    SELECT library_id,source_id AS item_id FROM ferrex.catalog_episode_slices WHERE active
    UNION ALL
    SELECT library_id,item_id FROM ferrex.catalog_episode_slices WHERE NOT active;

ALTER VIEW ferrex.catalog_entries RENAME TO catalog_all_entries;
CREATE VIEW ferrex.catalog_entries AS
  SELECT e.* FROM ferrex.catalog_all_entries e
   WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                      WHERE s.library_id=e.library_id AND s.item_id=e.id);

ALTER VIEW ferrex.catalog_manifest_parts RENAME TO catalog_all_parts;
CREATE VIEW ferrex.catalog_manifest_parts AS
  SELECT p.* FROM ferrex.catalog_all_parts p
   WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                      WHERE s.library_id=p.library_id AND s.item_id=p.item_id);

CREATE OR REPLACE VIEW ferrex.catalog_episode_cuts AS
WITH cuts AS (
    SELECT n.library_id,n.item_id,
           n.notes #>> '{anime,episode_key}' AS work,
           n.notes #>> '{anime,timeline}' AS timeline,
           coalesce((n.notes #>> '{anime,preferred_cut}')::boolean,false) AS preferred,
           coalesce((n.notes #>> '{anime,version}')::integer,1) AS version,
           coalesce(n.notes #>> '{anime,cut}',nullif(concat_ws(' · ',
              n.notes #>> '{anime,group}', 'v' || (n.notes #>> '{anime,version}'),
              n.notes #>> '{anime,format}',a.video_codec),''),i.title) AS label,
           coalesce(b.end_ms-b.start_ms,a.duration_ms) AS duration_ms,(a.available AND a.root_path=ANY(l.paths)) AS available
      FROM ferrex.catalog_media_notes n
      JOIN ferrex.catalog_items i ON i.library_id=n.library_id AND i.id=n.item_id

      JOIN LATERAL (
          SELECT p.asset_id,p.start_ms,p.end_ms
            FROM ferrex.catalog_manifest_parts p
           WHERE p.library_id=n.library_id AND p.item_id=n.item_id AND p.position=0 AND NOT p.film_file
           ORDER BY p.preference,p.edition_id,p.rendition_id
           LIMIT 1
      ) b ON true
      JOIN ferrex.catalog_assets a ON a.library_id=n.library_id AND a.id=b.asset_id
      JOIN ferrex.libraries l ON l.id=n.library_id AND l.enabled
     WHERE n.notes #>> '{anime,episode_key}' IS NOT NULL
       AND i.family='mixed_video' AND i.kind='tv.episode'
)
SELECT c.*,first_value(c.item_id) OVER (
        PARTITION BY c.library_id,c.work
        ORDER BY c.available DESC,c.preferred DESC,c.version DESC,c.item_id) AS primary_item,
       count(*) OVER (PARTITION BY c.library_id,c.work) AS variants
  FROM cuts c;


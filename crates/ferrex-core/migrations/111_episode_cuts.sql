-- Only an explicit source ID within the same library can join editions.
-- The physical item, receipts, bookmarks and offline permits remain distinct.
CREATE INDEX catalog_episode_keys ON ferrex.catalog_media_notes
    (library_id, (notes #>> '{anime,episode_key}'))
    WHERE (notes #>> '{anime,episode_key}') IS NOT NULL;

CREATE VIEW ferrex.catalog_episode_cuts AS
WITH cuts AS (
    SELECT n.library_id,n.item_id,
           n.notes #>> '{anime,episode_key}' AS work,
           n.notes #>> '{anime,timeline}' AS timeline,
           coalesce((n.notes #>> '{anime,preferred_cut}')::boolean,false) AS preferred,
           coalesce((n.notes #>> '{anime,version}')::integer,1) AS version,
           coalesce(n.notes #>> '{anime,cut}',nullif(concat_ws(' · ',
              n.notes #>> '{anime,group}', 'v' || (n.notes #>> '{anime,version}'),
              n.notes #>> '{anime,format}',a.video_codec),''),i.title) AS label,
           a.duration_ms,(a.available AND a.root_path=ANY(l.paths)) AS available
      FROM ferrex.catalog_media_notes n
      JOIN ferrex.catalog_items i ON i.library_id=n.library_id AND i.id=n.item_id
      JOIN ferrex.catalog_local_bindings b ON b.library_id=n.library_id AND b.item_id=n.item_id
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

-- Treat the preferred release as one stop within a generated order. Never
-- hide a hand-authored occurrence or an order unique to the alternate cut.
-- Oversize clusters remain independently reachable for correction.
-- Decide once per occurrence. Joining every pair of placements first
-- causes a quadratic number of lookups on a fresh (unanalyzed) import.
CREATE FUNCTION ferrex.catalog_superseded(lib uuid, occurrence uuid, child uuid) RETURNS boolean
LANGUAGE plpgsql STABLE STRICT PARALLEL SAFE AS $$
DECLARE
    episode_key text;
    preferred uuid;
BEGIN
    SELECT n.notes #>> '{anime,episode_key}' INTO episode_key
      FROM ferrex.catalog_media_notes n
     WHERE n.library_id=lib AND n.item_id=child
       AND n.notes #>> '{anime,episode_key}' IS NOT NULL;
    IF episode_key IS NULL THEN
        RETURN false;
    END IF;
    SELECT c.primary_item INTO preferred
      FROM ferrex.catalog_episode_cuts c
     WHERE c.library_id=lib AND c.work=episode_key AND c.item_id=child
       AND c.variants<=17 AND c.primary_item<>child;
    IF preferred IS NULL THEN
        RETURN false;
    END IF;
    RETURN EXISTS (
       SELECT FROM ferrex.catalog_placements p
       JOIN ferrex.catalog_placements peer ON peer.library_id=p.library_id
            AND peer.parent_id=p.parent_id AND peer.scheme=p.scheme AND peer.local_sort IS NOT NULL
            AND peer.child_id=preferred
       WHERE p.library_id=lib AND p.id=occurrence AND p.local_sort IS NOT NULL
    );
END $$;

CREATE VIEW ferrex.catalog_play_order AS
SELECT o.*
  FROM ferrex.catalog_orderings o
 WHERE NOT ferrex.catalog_superseded(o.library_id,o.id,o.child_id);

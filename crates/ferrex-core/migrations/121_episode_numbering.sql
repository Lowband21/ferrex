-- A warning is about a pair of adjacent episodes in one regular season.
-- Never infer a missing film, extra, fractional episode or cross-season link.
CREATE FUNCTION ferrex.catalog_gap_from(lib uuid, episode_id uuid) RETURNS uuid
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT prior.child_id
      FROM ferrex.catalog_placements p
      JOIN ferrex.catalog_media_notes here ON here.library_id=p.library_id AND here.item_id=p.child_id
      JOIN LATERAL (
         SELECT x.child_id FROM ferrex.catalog_placements x
          WHERE x.library_id=p.library_id AND x.parent_id=p.parent_id
            AND x.scheme='episode' AND x.position<p.position AND x.local_sort IS NOT NULL
          ORDER BY x.position DESC LIMIT 1
      ) prior ON true
      JOIN ferrex.catalog_media_notes earlier ON earlier.library_id=p.library_id AND earlier.item_id=prior.child_id
     WHERE p.library_id=lib AND p.child_id=episode_id AND p.scheme='episode' AND p.local_sort IS NOT NULL
       AND (here.notes#>>'{anime,season}') ~ '^[1-9][0-9]*$'
       AND coalesce(here.notes#>>'{anime,optional}','false')='false'
       AND coalesce(earlier.notes#>>'{anime,optional}','false')='false'
       AND CASE WHEN (here.notes#>>'{anime,episode}') ~ '^[0-9]{1,8}$'
                 AND (earlier.notes#>>'{anime,episode}') ~ '^[0-9]{1,8}$'
                THEN (here.notes#>>'{anime,episode}')::int > (earlier.notes#>>'{anime,episode}')::int+1
                ELSE false END
     LIMIT 1
$$;

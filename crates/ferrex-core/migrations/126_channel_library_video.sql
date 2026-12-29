-- Finite channel payloads already contain typed video IDs. Match their
-- type as well as the reference and grant. Keep the library switch at read
-- time so an old lineup cannot authorize a later, disabled library.
CREATE OR REPLACE FUNCTION ferrex.content_account_can_read_entries(p_account uuid, p_entries jsonb)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (
        SELECT FROM jsonb_array_elements(COALESCE(p_entries, '[]'::jsonb)) entry
        CROSS JOIN LATERAL (SELECT COALESCE(
            entry->'media_id'->>'Movie',entry->'media_id'->>'Series',
            entry->'media_id'->>'Season',entry->'media_id'->>'Episode')::uuid AS media) k
        WHERE NOT ferrex.content_account_can_read_media(p_account,k.media)
          AND NOT EXISTS (
              SELECT FROM ferrex.catalog_collection_media v
               WHERE v.id=k.media AND v.enabled
                 AND ((v.kind='movie' AND entry->'media_id' ? 'Movie')
                   OR (v.kind='episode' AND entry->'media_id' ? 'Episode'))
                 AND ferrex.content_account_can_read_library(p_account,v.library_id)
          )
    )
$$;

-- Expand in the same authored order as the viewer's series detail. Include
-- an interleaved feature. A version completed on another cut also counts.
CREATE FUNCTION ferrex.catalog_channel_series(
    account uuid, parents uuid[], libraries uuid[], maximum integer
)
RETURNS TABLE(parent uuid,media uuid,kind text)
LANGUAGE sql STABLE AS $$
    SELECT s.id,c.id,c.kind
      FROM ferrex.catalog_collection_media s
      LEFT JOIN ferrex.catalog_viewers pref ON pref.account_id=account
           AND pref.library_id=s.library_id AND pref.item_id=s.item_id
      JOIN ferrex.catalog_play_order o ON o.library_id=s.library_id AND o.parent_id=s.item_id
           AND o.scheme=CASE WHEN pref.watch_order IS NOT NULL AND EXISTS (
               SELECT FROM ferrex.catalog_placements p WHERE p.library_id=s.library_id
                  AND p.parent_id=s.item_id AND p.scheme=pref.watch_order
           ) THEN pref.watch_order ELSE 'story' END
      JOIN ferrex.catalog_collection_media c ON c.library_id=o.library_id AND c.item_id=o.child_id
           AND c.kind IN ('movie','episode') AND c.enabled
      JOIN ferrex.catalog_entries e ON e.library_id=c.library_id AND e.id=c.item_id AND e.available
      LEFT JOIN ferrex.catalog_viewers seen ON seen.account_id=account AND seen.library_id=c.library_id AND seen.item_id=c.item_id
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=c.library_id AND n.item_id=c.item_id
     WHERE s.id=ANY(parents) AND s.enabled AND s.library_id=ANY(libraries) AND s.kind='series'
       AND ferrex.content_account_can_read_library(account,s.library_id)
       AND NOT coalesce(seen.finished OR seen.plays>0,false)
       AND NOT EXISTS (
            SELECT FROM ferrex.catalog_media_notes peer JOIN ferrex.catalog_viewers v
                ON v.library_id=peer.library_id AND v.item_id=peer.item_id
             WHERE c.kind='episode' AND v.account_id=account AND (v.finished OR v.plays>0)
               AND peer.library_id=c.library_id AND peer.notes#>>'{anime,episode_key}'=n.notes#>>'{anime,episode_key}'
       )
     ORDER BY s.id,(coalesce(seen.position_ms,0)>0) DESC,o.position,c.id
     LIMIT greatest(maximum,0)
$$;

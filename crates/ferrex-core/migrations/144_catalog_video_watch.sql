-- A manual decision belongs to the release where it was made. Keep the
-- ledger key library-qualified even when two libraries reuse an item UUID.
-- The review protocol still uses its original source keys to name links.
CREATE FUNCTION ferrex.catalog_video_watch_key(lib uuid, item uuid)
RETURNS text LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT 'mixed:' || lib::text || ':' || item::text
$$;

CREATE OR REPLACE FUNCTION ferrex.watch_group_members(roots text[])
RETURNS TABLE(group_key text, member text, library_id uuid, item_id uuid)
LANGUAGE sql STABLE AS $$
    SELECT DISTINCT root,root,NULL::uuid,NULL::uuid FROM unnest(roots) r(root)
       WHERE starts_with(root,'v1:')
    UNION ALL
    SELECT target_key,CASE WHEN starts_with(source_key,'mixed:')
                       THEN ferrex.catalog_video_watch_key(library_id,item_id)
                       ELSE source_key END,library_id,item_id
      FROM ferrex.reviewed_watch_versions WHERE target_key=ANY(roots)
$$;

-- As for playback, only an explicit episode identity shares status between
-- cuts. Resolve current membership on read so a correction can separate them
-- again. Positions and edit revisions always stay with the original item.
CREATE VIEW ferrex.catalog_watch_peers AS
    SELECT library_id,id AS item_id,id AS peer_id FROM ferrex.catalog_items
     WHERE family='mixed_video' AND kind IN ('film.movie','tv.episode')
    UNION ALL
    SELECT n.library_id,n.item_id,p.item_id
      FROM ferrex.catalog_media_notes n
      JOIN ferrex.catalog_media_notes p ON p.library_id=n.library_id AND p.item_id<>n.item_id
       AND p.notes#>>'{anime,episode_key}'=n.notes#>>'{anime,episode_key}'
      JOIN ferrex.catalog_items i ON i.library_id=n.library_id AND i.id=n.item_id
      JOIN ferrex.catalog_items j ON j.library_id=p.library_id AND j.id=p.item_id
     WHERE i.family='mixed_video' AND i.kind='tv.episode' AND j.kind='tv.episode'
       AND n.notes#>>'{anime,episode_key}' IS NOT NULL;

CREATE INDEX catalog_video_decisions_by_viewer ON ferrex.watch_events(owner_id,canonical_media_key,event_order DESC)
    WHERE starts_with(canonical_media_key,'mixed:') AND undone_by IS NULL;

CREATE VIEW ferrex.catalog_video_decisions AS
    SELECT owner_id AS account_id,(media_id->>'library')::uuid AS library_id,
           (media_id->>'item')::uuid AS item_id,event_order,created_at,
           status_contribution AS watched,count_contribution AS points
      FROM ferrex.watch_events
     WHERE starts_with(canonical_media_key,'mixed:') AND undone_by IS NULL;

-- Reviewed groups already replay ledger events and playback together.
-- Outside a group, introduce an override only after a manual decision.
-- A subsequent completed session wins over a reset. An old offline receipt
-- or another checkpoint from a previously finished session does not.
CREATE OR REPLACE VIEW ferrex.shared_catalog_completions AS
    SELECT l.library_id,l.item_id,g.owner_id AS account_id,g.is_watched,g.completion_count
      FROM ferrex.reviewed_watch_versions l
      JOIN ferrex.user_global_watch_state g ON g.canonical_media_key=l.target_key
     WHERE starts_with(l.source_key,'mixed:')
    UNION ALL
    SELECT m.library_id,m.item_id,m.account_id,
           m.watched OR coalesce(s.completed_at>m.decided_at,false),
           m.completions + coalesce(s.plays,0)
      FROM (
        SELECT p.library_id,p.item_id,d.account_id,
               (array_agg(d.watched ORDER BY d.event_order DESC))[1] AS watched,
               max(d.created_at) AS decided_at,sum(d.points) AS completions
          FROM ferrex.catalog_video_decisions d
          JOIN ferrex.catalog_watch_peers p ON p.library_id=d.library_id AND p.peer_id=d.item_id
         GROUP BY p.library_id,p.item_id,d.account_id
      ) m
      CROSS JOIN LATERAL (
        SELECT sum(v.plays)::bigint AS plays,
               max((SELECT max(coalesce(h.video_completed_at,h.last_play))
                     FROM ferrex.catalog_history h WHERE h.account_id=m.account_id
                       AND h.library_id=p.library_id AND h.item_id=p.peer_id AND h.finished)) AS completed_at
          FROM ferrex.catalog_watch_peers p
          LEFT JOIN ferrex.catalog_viewers v ON v.account_id=m.account_id
           AND v.library_id=p.library_id AND v.item_id=p.peer_id
         WHERE p.library_id=m.library_id AND p.item_id=m.item_id
      ) s
     WHERE NOT EXISTS (SELECT FROM ferrex.reviewed_watch_versions r
                        WHERE r.library_id=m.library_id AND r.item_id=m.item_id);

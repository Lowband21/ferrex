-- Only a digest of the ordered rows stays with a preview. One proposed
-- mapping is one source against the provider and its already merged copies.
WITH pairs AS MATERIALIZED (
    SELECT * FROM jsonb_to_recordset($1) p(library_id uuid,item_id uuid,source_key text,target_key text,additional uuid[])
), members AS MATERIALIZED (
    SELECT p.item_id AS pair,true AS here,p.library_id,p.item_id,p.source_key AS member FROM pairs p
    UNION ALL
    SELECT p.item_id,true,p.library_id,m.item_id,'mixed:'||m.item_id::text
      FROM pairs p CROSS JOIN LATERAL unnest(p.additional) m(item_id)
    UNION ALL
    SELECT p.item_id,false,NULL,NULL,p.target_key FROM pairs p
    UNION ALL
    SELECT p.item_id,false,m.library_id,m.item_id,m.source_key
      FROM pairs p JOIN ferrex.reviewed_watch_versions m ON m.target_key=p.target_key AND m.primary_item<>p.item_id
), concrete AS MATERIALIZED (
    SELECT m.pair,m.here,m.member,t.media_uuid,t.file_id
      FROM members m JOIN ferrex.ordinary_watch_titles t ON t.watch_key=m.member
), episode_keys AS MATERIALIZED (
    SELECT pair,here,member,split_part(member,':',4)::bigint AS series,
           split_part(member,':',5)::int AS season,split_part(member,':',6)::int AS episode
      FROM members WHERE starts_with(member,'v1:tmdb:episode:')
), plays AS (
    SELECT m.pair,m.here,g.owner_id,g.completion_count AS plays
      FROM members m JOIN ferrex.user_global_watch_state g ON g.canonical_media_key=m.member
    UNION ALL
    SELECT m.pair,m.here,v.account_id,coalesce(max(x.completion_count),sum(v.plays)::bigint)
      FROM members m JOIN ferrex.catalog_viewers v ON v.library_id=m.library_id AND v.item_id=m.item_id
      LEFT JOIN ferrex.shared_catalog_completions x ON x.account_id=v.account_id AND x.library_id=v.library_id AND x.item_id=v.item_id
     WHERE starts_with(m.member,'mixed:')
     GROUP BY m.pair,m.here,v.account_id
    UNION ALL
    SELECT m.pair,m.here,x.account_id,x.completion_count FROM members m
      JOIN ferrex.shared_catalog_completions x ON x.library_id=m.library_id AND x.item_id=m.item_id
     WHERE starts_with(m.member,'mixed:')
), counts AS (
    SELECT pair,here,owner_id,max(plays) AS n FROM plays GROUP BY pair,here,owner_id
), activity AS (
    SELECT m.pair,m.here,m.member,g.owner_id,g.is_watched AS watched,
           NULL::text AS bookmark,jsonb_build_array('global',g.revision,g.is_watched,
             g.completion_count,g.last_completed_at,g.latest_status_event_id) AS data
      FROM members m JOIN ferrex.user_global_watch_state g ON g.canonical_media_key=m.member
    UNION ALL
    SELECT m.pair,m.here,m.member,e.owner_id,NULL,NULL,
           jsonb_build_array('events',count(*),max(e.event_order),count(e.undone_by),max(e.event_order) FILTER(WHERE e.undone_by IS NULL))
      FROM members m JOIN ferrex.watch_events e ON e.canonical_media_key=
          CASE WHEN starts_with(m.member,'mixed:') THEN ferrex.catalog_video_watch_key(m.library_id,m.item_id)
               ELSE m.member END
     GROUP BY m.pair,m.here,m.member,e.owner_id
    UNION ALL
    SELECT m.pair,m.here,m.member,h.account_id,NULL,NULL,
           jsonb_build_array('history',count(*),max(h.last_play),count(*) FILTER(WHERE h.finished),max(h.video_completed_at))
      FROM members m JOIN ferrex.catalog_history h ON h.library_id=m.library_id AND h.item_id=m.item_id
     WHERE starts_with(m.member,'mixed:') GROUP BY m.pair,m.here,m.member,h.account_id
    UNION ALL
    SELECT m.pair,m.here,m.member,a.owner_id,NULL,NULL,jsonb_build_array('action',a.revision)
      FROM members m JOIN ferrex.watch_ordinary_mutations a ON a.canonical_media_key=m.member
    UNION ALL
    SELECT m.pair,m.here,m.member,p.user_id,NULL,
           CASE WHEN p.position>0 THEN CASE WHEN starts_with(m.member,'v1:tmdb:episode:')
                           THEN m.member ELSE m.media_uuid::text END END,
           jsonb_build_array('play',p.media_uuid,p.position,p.duration,p.last_watched)
      FROM concrete m JOIN ferrex.user_watch_progress p
        ON p.media_uuid IN (m.media_uuid,m.file_id)
    UNION ALL
    SELECT m.pair,m.here,m.member,c.user_id,NULL,NULL,
           jsonb_build_array('completion',c.media_uuid,c.completed_at)
      FROM concrete m JOIN ferrex.user_completed_media c
        ON c.media_uuid IN (m.media_uuid,m.file_id)
    UNION ALL
    SELECT m.pair,m.here,m.member,r.user_id,NULL,
           CASE WHEN r.position>0 AND NOT r.is_completed THEN m.media_uuid::text END,
           jsonb_build_array('resume',r.episode_id,r.position,r.duration,r.last_watched,r.is_completed)
      FROM concrete m JOIN ferrex.user_resume_local_episodes r ON r.episode_id=m.media_uuid
    UNION ALL
    SELECT m.pair,m.here,m.member,r.user_id,NULL,
           CASE WHEN r.position>0 THEN m.media_uuid::text END,
           jsonb_build_array('movie',r.media_uuid,r.position,r.duration,r.last_watched)
      FROM concrete m JOIN ferrex.user_resume_movies r ON r.media_uuid=m.media_uuid
    UNION ALL
    -- A provider bookmark survives the last physical copy. Include it
    -- even if there is no current episode reference at this coordinate.
    SELECT k.pair,k.here,k.member,u.user_id,NULL,
           CASE WHEN u.position>0 AND NOT u.is_completed THEN k.member END,
           jsonb_build_array('episode',u.last_media_uuid,u.position,u.duration,u.last_watched,u.is_completed)
      FROM episode_keys k JOIN ferrex.user_episode_state u
        ON u.tmdb_series_id=k.series AND u.season_number=k.season AND u.episode_number=k.episode
    UNION ALL
    SELECT k.pair,k.here,k.member,r.user_id,NULL,
           CASE WHEN r.position>0 AND NOT r.is_completed THEN k.member END,
           jsonb_build_array('direct_episode',r.position,r.duration,r.last_watched,r.is_completed)
      FROM episode_keys k JOIN ferrex.user_resume_episodes r
        ON r.tmdb_series_id=k.series AND r.season_number=k.season AND r.episode_number=k.episode
    UNION ALL
    SELECT m.pair,m.here,m.member,p.account_id,NULL,
           CASE WHEN v.position_ms>0 AND NOT v.finished THEN p.edition_id::text END,
           jsonb_build_array('position',p.edition_id,p.revision,p.manifest_revision,p.location)
      FROM members m JOIN ferrex.catalog_positions p ON p.library_id=m.library_id AND p.item_id=m.item_id
      LEFT JOIN ferrex.catalog_viewers v ON v.account_id=p.account_id AND v.library_id=p.library_id AND v.item_id=p.item_id
     WHERE starts_with(m.member,'mixed:')
    UNION ALL
    SELECT m.pair,m.here,m.member,v.account_id,
           coalesce(x.is_watched,v.finished OR v.plays>0),NULL,
           jsonb_build_array('view',v.plays,v.finished,v.position_ms,v.last_play)
      FROM members m JOIN ferrex.catalog_viewers v ON v.library_id=m.library_id AND v.item_id=m.item_id
      LEFT JOIN ferrex.shared_catalog_completions x ON x.account_id=v.account_id AND x.library_id=v.library_id AND x.item_id=v.item_id
     WHERE starts_with(m.member,'mixed:') AND (v.plays>0 OR v.finished OR v.position_ms IS NOT NULL)
    UNION ALL
    SELECT m.pair,m.here,m.member,g.account_id,g.is_watched,NULL,
           jsonb_build_array('shared',g.is_watched,g.completion_count)
      FROM members m JOIN ferrex.shared_catalog_completions g ON g.library_id=m.library_id AND g.item_id=m.item_id
     WHERE starts_with(m.member,'mixed:')
)
SELECT a.pair AS "item!",a.owner_id AS "owner!",a.here AS "here!",
       coalesce(bool_or(a.watched),false) AS "watched!",
       count(DISTINCT a.bookmark) AS "bookmarks!",
       coalesce(max(c.n),0)::bigint AS "plays!",
       coalesce(seq.global_watch_ready,false) AS "ready!",
       sha256(convert_to(jsonb_agg(jsonb_build_array(a.member,a.data)
              ORDER BY a.member,a.data)::text,'UTF8')) AS "version!"
  FROM activity a
  LEFT JOIN counts c USING(pair,here,owner_id)
  LEFT JOIN ferrex.catalog_index_watch_sequence seq ON seq.account_id=a.owner_id
 GROUP BY a.pair,a.owner_id,a.here,seq.global_watch_ready
 ORDER BY a.pair,a.owner_id,a.here

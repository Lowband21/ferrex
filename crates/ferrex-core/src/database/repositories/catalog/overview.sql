-- Resolve the current viewer's place in one published order. Versions
-- share watched state. The actual file owns its playback clock.
WITH chapters AS MATERIALIZED (
    SELECT p.child_id AS item,p.position AS ordinal,e.available,e.kind='film.movie' AS film,
           n.notes#>>'{anime,episode_key}' AS work,
           n.notes#>>'{anime,season}' AS season,
           n.notes#>>'{anime,episode}' AS number,n.notes#>>'{anime,absolute}' AS absolute
      FROM ferrex.catalog_placements p
      JOIN ferrex.catalog_entries e ON e.library_id=p.library_id AND e.id=p.child_id AND e.kind IN ('tv.episode','film.movie')
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=p.library_id AND n.item_id=p.child_id
     WHERE p.library_id=$1 AND p.parent_id=$2 AND p.scheme=$3
       AND NOT ferrex.catalog_superseded(p.library_id,p.id,p.child_id)
), versions AS (
    SELECT ordinal,item,available FROM chapters
    UNION ALL
    SELECT c.ordinal,i.id,i.available
      FROM chapters c
      JOIN ferrex.catalog_media_notes n ON c.work IS NOT NULL AND n.library_id=$1
            AND n.notes#>>'{anime,episode_key}'=c.work AND n.item_id<>c.item
      JOIN ferrex.catalog_entries i ON i.library_id=$1 AND i.id=n.item_id AND i.kind='tv.episode'
), activity AS (
    SELECT DISTINCT ON (d.ordinal) d.ordinal,d.item,d.available,v.position_ms,v.last_play,v.finished,
           bool_or(v.finished OR v.plays>0) OVER(PARTITION BY d.ordinal) AS watched
      FROM versions d
      JOIN ferrex.catalog_viewers v ON v.library_id=$1 AND v.item_id=d.item AND v.account_id=$4
     ORDER BY d.ordinal,v.last_play DESC NULLS LAST,d.item
), progress AS (
    SELECT c.*,a.last_play,coalesce(s.is_watched,a.watched,false) AS watched,
           CASE WHEN can.resume THEN a.position_ms END AS ms,
           CASE WHEN can.resume AND a.item<>c.item THEN a.item END AS resume_cut
      FROM chapters c
      LEFT JOIN activity a ON a.ordinal=c.ordinal
      LEFT JOIN ferrex.shared_catalog_completions s ON s.account_id=$4 AND s.library_id=$1 AND s.item_id=c.item
      -- A manual completion advances the series without deleting a file's
      -- bookmark. A newer partial rewatch can become the next action again.
      LEFT JOIN LATERAL (
        SELECT d.watched,d.created_at
          FROM ferrex.catalog_watch_peers p
          JOIN ferrex.catalog_video_decisions d ON d.library_id=p.library_id AND d.item_id=p.peer_id
         WHERE p.library_id=$1 AND p.item_id=c.item AND d.account_id=$4
           AND a.available AND NOT a.finished AND a.position_ms>0 AND s.is_watched
         ORDER BY d.event_order DESC LIMIT 1
      ) mark ON true
      CROSS JOIN LATERAL (
        SELECT a.available AND NOT a.finished AND a.position_ms>0
               AND NOT coalesce(mark.watched AND mark.created_at>=a.last_play,false) AS resume
      ) can
), recent AS (
    SELECT ordinal,ms FROM progress WHERE last_play IS NOT NULL
     ORDER BY last_play DESC,ordinal DESC LIMIT 1
), focus AS (
    SELECT p.* FROM progress p LEFT JOIN recent r ON true
     WHERE (p.available OR p.resume_cut IS NOT NULL)
       AND ((p.ordinal=r.ordinal AND r.ms IS NOT NULL) OR NOT p.watched)
     ORDER BY CASE WHEN p.ordinal=r.ordinal AND r.ms IS NOT NULL THEN 0
                   WHEN r.ordinal IS NULL OR p.ordinal>r.ordinal THEN 1 ELSE 2 END,p.ordinal
     LIMIT 1
), counts AS (
    SELECT count(*) FILTER(WHERE NOT film) AS episodes,count(*) FILTER(WHERE film) AS films,
           count(*) FILTER(WHERE watched) AS watched FROM progress
)
SELECT c.episodes AS "episodes!",c.films AS "films!",coalesce(f.film,false) AS "film!",c.watched AS "watched!",
       (SELECT count(*) FROM ferrex.catalog_placements
         WHERE library_id=$1 AND parent_id=$2 AND scheme='season') AS "seasons!",
       f.ordinal AS "ordinal?",f.item AS "item?",f.ms AS "ms?",f.resume_cut AS "resume_cut?",
       suggested.title AS "next_title?",
       f.number AS "number?",f.absolute AS "absolute?",f.season AS "season?",
       (SELECT p.parent_id FROM ferrex.catalog_placements p
           JOIN ferrex.catalog_placements s ON s.library_id=p.library_id AND s.parent_id=$2
              AND s.child_id=p.parent_id AND s.scheme='season'
         WHERE p.library_id=$1 AND p.child_id=f.item AND p.scheme='episode'
         ORDER BY s.position,p.position LIMIT 1) AS "season_item?",
       (f.item IS NOT NULL AND NOT f.film AND $3 IN ('story','broadcast','episode','absolute')
        AND ferrex.catalog_gap_from($1,f.item) IS NOT NULL) AS "gap!"
  FROM counts c LEFT JOIN focus f ON true
  LEFT JOIN ferrex.catalog_items suggested
    ON suggested.library_id=$1 AND suggested.id=coalesce(f.resume_cut,f.item)

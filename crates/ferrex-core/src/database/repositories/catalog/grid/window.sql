-- $1 library, $2 account, $3 view, $4 literal search, $5 activity,
-- $6/$7 axes and labels, $8 sort, $9 descending, $10 limit, $11 offset,
-- $12 Anime, $13 needs viewer facts before paging, $14 needs tags before paging.
-- A custom plan folds away unused filters, joins and sort keys. Keep the
-- common title walk on catalog_items_by_kind_title and catalog_video_recordings.
WITH topic_matches AS MATERIALIZED (
    SELECT t.item_id
      FROM unnest($6::text[], $7::text[]) f(axis,label)
      JOIN ferrex.catalog_visible_topics t
        ON t.library_id=$1 AND t.axis=f.axis AND lower(t.label)=lower(f.label)
     GROUP BY t.item_id HAVING count(DISTINCT t.axis)=cardinality($6)
), related AS MATERIALIZED (
    -- A single recording must match every filter before its album, artist
    -- or folder qualifies. Episode filters use the owning series' terms.
    SELECT item_id FROM topic_matches
    UNION
    SELECT p.parent_id FROM topic_matches t
      JOIN ferrex.catalog_placements p ON p.library_id=$1 AND p.child_id=t.item_id
     WHERE NOT $12::boolean AND $3::text NOT IN ('songs','videos')
    UNION
    SELECT p.child_id FROM topic_matches t
      JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=t.item_id AND i.kind='tv.series'
      JOIN ferrex.catalog_placements p ON p.library_id=$1 AND p.parent_id=t.item_id
      JOIN ferrex.catalog_items e ON e.library_id=$1 AND e.id=p.child_id AND e.kind='tv.episode'
     WHERE $12 AND $3 IN ('episodes','all','library')
    UNION
    SELECT f.parent_id FROM topic_matches t
      JOIN ferrex.catalog_placements p ON p.library_id=$1 AND p.parent_id=t.item_id
      JOIN ferrex.catalog_placements f ON f.library_id=$1 AND f.child_id=p.child_id
      JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=f.parent_id AND i.kind='tv.franchise'
     WHERE $12 AND $3 IN ('franchises','all')
), visible AS NOT MATERIALIZED (
    SELECT i.id,i.kind,i.title,i.created_at
      FROM ferrex.catalog_items i
     WHERE i.library_id=$1
       AND ($4::text='' OR i.id IN (
           SELECT m.item_id FROM ferrex.catalog_local_matches(ARRAY[$1]::uuid[],$4) m
            WHERE m.library_id=$1))
       AND (cardinality($6)=0 OR i.id IN (SELECT item_id FROM related))
       AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                        WHERE s.library_id=$1 AND s.item_id=i.id)
       AND (NOT EXISTS (SELECT FROM ferrex.catalog_groups g
                         WHERE g.library_id=$1 AND g.item_id=i.id)
            OR EXISTS (SELECT FROM ferrex.catalog_placements p
                        WHERE p.library_id=$1 AND p.parent_id=i.id))
       AND (NOT $12 OR $4<>'' OR ($3<>'episodes' AND $5::text<>'unplayed')
            OR NOT EXISTS (SELECT FROM ferrex.catalog_episode_cuts c
                WHERE c.library_id=$1 AND c.item_id=i.id
                  AND c.primary_item<>c.item_id AND c.variants<=17))
       AND CASE $3
         WHEN 'all' THEN i.kind<>'music.folder'
         WHEN 'library' THEN ($4<>'' AND i.kind NOT IN ('tv.season','music.folder'))
           OR i.kind NOT IN ('tv.episode','tv.season','tv.franchise','music.artist','music.genre','music.folder')
              AND (i.kind<>'music.recording' OR NOT EXISTS (
                   SELECT FROM ferrex.catalog_placements p
                    WHERE p.library_id=$1 AND p.child_id=i.id AND p.scheme IN ('album','videos')))
         WHEN 'albums' THEN i.kind='music.release'
         WHEN 'artists' THEN i.kind='music.artist'
         WHEN 'genres' THEN i.kind='music.genre'
         WHEN 'folders' THEN i.kind='music.folder' AND ($4<>'' OR EXISTS (
              SELECT FROM ferrex.catalog_groups g WHERE g.library_id=$1
                AND g.item_id=i.id AND g.folder_depth=0))
         WHEN 'songs' THEN i.kind='music.recording' AND NOT EXISTS (
              SELECT FROM ferrex.catalog_media_notes n WHERE n.library_id=$1
                AND n.item_id=i.id AND n.notes#>>'{music,video}'='true')
         WHEN 'videos' THEN i.kind='music.recording' AND EXISTS (
              SELECT FROM ferrex.catalog_media_notes n WHERE n.library_id=$1
                AND n.item_id=i.id AND n.notes#>>'{music,video}'='true')
         WHEN 'series' THEN i.kind='tv.series'
         WHEN 'franchises' THEN i.kind='tv.franchise'
         WHEN 'films' THEN i.kind='film.movie'
         WHEN 'episodes' THEN i.kind='tv.episode'
         ELSE false END
), shared AS MATERIALIZED (
    SELECT item_id,is_watched,completion_count
      FROM ferrex.shared_catalog_completions
     WHERE $12 AND account_id=$2 AND library_id=$1
), versions AS MATERIALIZED (
    -- As in viewer_on, share earned plays and completion across confirmed
    -- versions, never a bookmark or a rating.
    SELECT n.notes#>>'{anime,episode_key}' AS work,
           sum(v.plays)::bigint AS plays,bool_or(v.finished) AS finished
      FROM ferrex.catalog_viewers v
      JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=v.item_id AND i.kind='tv.episode'
      JOIN ferrex.catalog_media_notes n ON n.library_id=$1 AND n.item_id=v.item_id
     WHERE $12 AND v.account_id=$2 AND v.library_id=$1
       AND n.notes#>>'{anime,episode_key}' IS NOT NULL
     GROUP BY 1
), activity AS NOT MATERIALIZED (
    SELECT i.id,i.kind,v.last_play,v.position_ms,coalesce(v.rating,0) AS rating,
           coalesce(v.favorite,false) AS favorite,
           coalesce(s.completion_count,k.plays,v.plays,0) AS plays,
           coalesce(s.is_watched,k.finished,v.finished,false) AS finished,
           coalesce(s.is_watched,k.plays>0,v.plays>0,false) AS played
      FROM ferrex.catalog_items i
      LEFT JOIN ferrex.catalog_viewers v ON v.library_id=$1 AND v.account_id=$2 AND v.item_id=i.id
      LEFT JOIN shared s ON s.item_id=i.id
      LEFT JOIN ferrex.catalog_media_notes n ON $12 AND i.kind='tv.episode'
        AND n.library_id=$1 AND n.item_id=i.id
      LEFT JOIN versions k ON k.work=n.notes#>>'{anime,episode_key}'
     WHERE i.library_id=$1
), progress AS NOT MATERIALIZED (
    SELECT a.id,a.rating,a.favorite,a.position_ms,
           coalesce(g.latest,a.last_play) AS last_play,
           coalesce(g.plays,a.plays) AS plays,
           coalesce(g.finished,a.finished) AS finished,
           coalesce(g.started,a.played) AS played,
           coalesce(g.started AND NOT g.finished,
                    a.last_play IS NOT NULL AND NOT a.finished AND a.position_ms>0) AS resume
      FROM activity a
      LEFT JOIN LATERAL (
          SELECT max(c.last_play) AS latest,sum(c.plays)::bigint AS plays,
                 bool_or(c.played OR c.finished OR coalesce(c.position_ms>0,false)) AS started,
                 bool_and(c.finished) AS finished
            FROM ferrex.catalog_placements p
            JOIN activity c ON c.id=p.child_id
           WHERE $3 IN ('albums','series','library','all')
             AND a.kind IN ('music.release','tv.series')
             AND p.library_id=$1 AND p.parent_id=a.id
             AND p.scheme=CASE WHEN $12 THEN 'story' ELSE 'album' END
             AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges r
                              WHERE r.library_id=$1 AND r.item_id=c.id)
      ) g ON true
), filtered AS NOT MATERIALIZED (
    SELECT i.*,v.plays,v.rating,v.last_play
      FROM visible i
      LEFT JOIN progress v ON $13::boolean AND v.id=i.id
     WHERE CASE $5
         WHEN '' THEN true
         WHEN 'favorites' THEN v.favorite
         WHEN 'rated' THEN v.rating>0
         WHEN 'recent' THEN v.last_play IS NOT NULL
         WHEN 'top' THEN v.plays>0
         WHEN 'unplayed' THEN i.kind IN ('music.release','tv.series','music.recording','film.movie','tv.episode')
                              AND NOT v.played
         WHEN 'resume' THEN v.resume
         ELSE false END
), metadata AS NOT MATERIALIZED (
    SELECT i.id,
           coalesce(n.notes#>>'{music,year}',n.notes#>>'{anime,year}',
                    n.notes#>>'{music,original_year}',left(n.notes#>>'{anime,released}',4),
                    extract(year FROM i.published_on)::text)::integer AS year,
           coalesce(CASE WHEN i.kind='music.release' THEN n.notes#>>'{music,album_artists,0}'
                         WHEN i.kind='music.artist' THEN i.title END,
                    n.notes#>>'{music,artists,0}',n.notes#>>'{music,album_artists,0}') AS artist,
           coalesce(n.notes#>>'{music,album}',CASE WHEN i.kind='music.release' THEN i.title END) AS album,
           coalesce(n.notes#>>'{music,release_id}',n.notes#>>'{music,album_artists,0}') AS edition,
           (n.notes#>>'{music,disc}')::integer AS disc,
           (n.notes#>>'{music,track}')::integer AS track,
           coalesce(c.duration_ms,(n.notes#>>'{music,duration_ms}')::bigint,a.duration_ms,
               CASE WHEN i.kind='music.release' THEN (
                   SELECT sum((song.notes#>>'{music,duration_ms}')::bigint)::bigint
                     FROM ferrex.catalog_placements tracks
                     JOIN ferrex.catalog_media_notes song ON song.library_id=$1 AND song.item_id=tracks.child_id
                    WHERE tracks.library_id=$1 AND tracks.parent_id=i.id AND tracks.scheme='album')
               WHEN i.kind IN ('music.recording','tv.episode','film.movie') AND $8::text='duration' THEN (
                   SELECT coalesce(mp.end_ms-mp.start_ms,mp.duration_ms)
                     FROM ferrex.catalog_manifest_parts mp
                    WHERE mp.library_id=$1 AND mp.item_id=i.id AND mp.position=0 AND NOT mp.film_file
                    ORDER BY mp.preference,mp.edition_id,mp.rendition_id LIMIT 1)
               END) AS duration
      FROM ferrex.catalog_items i
      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=$1 AND n.item_id=i.id
      LEFT JOIN ferrex.catalog_cue_tracks c ON c.library_id=$1 AND c.item_id=i.id AND c.active
      LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=$1 AND b.item_id=i.id
      LEFT JOIN ferrex.catalog_assets a ON a.library_id=$1 AND a.id=b.asset_id
     WHERE i.library_id=$1
), ranked AS NOT MATERIALIZED (
    SELECT i.id,lower(i.title) AS title,
           CASE $8::text WHEN 'added' THEN i.created_at WHEN 'last_play' THEN i.last_play END AS stamp,
           CASE $8 WHEN 'year' THEN m.year WHEN 'duration' THEN m.duration
                   WHEN 'plays' THEN i.plays WHEN 'rating' THEN i.rating END AS number,
           CASE $8 WHEN 'artist' THEN lower(m.artist) WHEN 'album' THEN lower(m.album) END AS name,
           CASE WHEN $8='artist' THEN lower(m.album) END AS release,
           CASE WHEN $8 IN ('artist','album') THEN lower(m.edition) END AS edition,
           CASE WHEN $8 IN ('artist','album') THEN coalesce(m.disc,1) END AS disc,
           CASE WHEN $8 IN ('artist','album') THEN m.track END AS track
      FROM filtered i LEFT JOIN metadata m ON $14::boolean AND m.id=i.id
), selection AS MATERIALIZED (
    SELECT (SELECT count(*) FROM filtered) AS total,
           ARRAY(SELECT id FROM ranked
                  ORDER BY CASE WHEN NOT $9::boolean THEN stamp END ASC NULLS LAST,
                           CASE WHEN $9 THEN stamp END DESC NULLS LAST,
                           CASE WHEN NOT $9 THEN number END ASC NULLS LAST,
                           CASE WHEN $9 THEN number END DESC NULLS LAST,
                           CASE WHEN NOT $9 THEN name END ASC NULLS LAST,
                           CASE WHEN $9 THEN name END DESC NULLS LAST,
                           release,edition,disc,track,
                           CASE WHEN $9 AND $8='title' THEN title END DESC,
                           CASE WHEN $9 AND $8='title' THEN id END DESC,
                           title,id
                  LIMIT $10 OFFSET $11) AS ids
)
-- The outer join preserves the count for empty windows and jumps past
-- the last item. Availability, art, summaries and tag lists are page-local.
SELECT s.total AS "total!",w.id AS "id?",e.kind AS "kind?",e.title AS "title?",
       e.revision AS "revision?",e.available AS "available?",art.revision AS "cover?",
       m.year AS "year?",m.artist AS "artist?",m.album AS "album?",m.disc AS "disc?",
       m.track AS "track?",coalesce(m.duration,part.duration) AS "duration?",
       n.notes#>>'{music,video}'='true' AS "video?",
       n.notes#>>'{anime,series}' AS "series?",n.notes#>>'{anime,season}' AS "season?",
       n.notes#>>'{anime,episode}' AS "episode?",n.notes#>>'{anime,absolute}' AS "absolute?",
       left(n.notes#>>'{anime,synopsis}',512) AS "synopsis?",
       ARRAY(SELECT left(value,96) FROM jsonb_array_elements_text(
           CASE WHEN $12 THEN n.notes#>'{anime,genres}' ELSE n.notes#>'{music,genres}' END)
           LIMIT 6) AS "genres!",
       coalesce(n.notes#>>'{music,codec}',part.codec,n.notes#>>'{anime,format}') AS "codec?",
       n.notes#>>'{music,bits_per_sample}' AS "bits?",n.notes#>>'{music,sample_rate}' AS "rate?",
       v.plays AS "plays?",v.position_ms AS "position?",v.favorite AS "favorite?",
       v.rating AS "rating?",v.finished AS "finished?"
  FROM selection s LEFT JOIN LATERAL unnest(s.ids) WITH ORDINALITY w(id,ord) ON true
  LEFT JOIN LATERAL (SELECT * FROM ferrex.catalog_entries x
                      WHERE x.library_id=$1 AND x.id=w.id LIMIT 1) e ON true
  LEFT JOIN LATERAL (SELECT * FROM progress x WHERE x.id=w.id LIMIT 1) v ON true
  LEFT JOIN LATERAL (SELECT * FROM metadata x WHERE x.id=w.id LIMIT 1) m ON true
  LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=$1 AND n.item_id=w.id
  LEFT JOIN ferrex.catalog_artwork art ON art.library_id=$1 AND art.item_id=w.id AND art.slot='cover'
  LEFT JOIN LATERAL (
       SELECT coalesce(p.end_ms-p.start_ms,p.duration_ms) AS duration,
              coalesce(a.video_codec,a.audio_codec) AS codec
         FROM ferrex.catalog_manifest_parts p
         JOIN ferrex.catalog_assets a ON a.library_id=$1 AND a.id=p.asset_id
        WHERE p.library_id=$1 AND p.item_id=w.id AND p.position=0 AND NOT p.film_file
        ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT 1
  ) part ON true
 ORDER BY w.ord

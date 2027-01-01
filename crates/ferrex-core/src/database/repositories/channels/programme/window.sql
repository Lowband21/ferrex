-- Turn an ordered set of members into a bounded channel window. The
-- ordinality lives on the source occurrence, never on the media ID.
WITH requested AS (
    SELECT i.member, i.library, i.subject, i.video, i.n
      FROM unnest($2::uuid[], $3::uuid[], $4::uuid[], $5::bool[])
           WITH ORDINALITY AS i(member,library,subject,video,n)
),
parents AS (
    SELECT r.*, coalesce(v.item_id,r.subject) AS item,
           d.library_type AS family, e.kind, pref.watch_order
      FROM requested r
      JOIN ferrex.catalog_directory d ON d.library_id=r.library AND d.enabled
      LEFT JOIN ferrex.catalog_collection_media v
        ON r.video AND d.library_type='mixed_video'
       AND v.library_id=r.library AND v.id=r.subject AND v.enabled
      LEFT JOIN ferrex.catalog_entries e
        ON e.library_id=r.library AND e.id=coalesce(v.item_id,r.subject)
      LEFT JOIN ferrex.catalog_viewers pref
        ON pref.account_id=$1 AND pref.library_id=r.library AND pref.item_id=e.id
     WHERE ferrex.content_account_can_read_library($1,r.library)
),
expanded AS (
    SELECT p.*, c.item AS child, c.ord
      FROM parents p LEFT JOIN LATERAL (
        SELECT p.item, 1::bigint AS ord
         WHERE p.kind IN ('film.movie','tv.episode','music.recording','personal.video','creator.video','podcast.episode')
        UNION ALL
        SELECT er.id, row_number() OVER(ORDER BY r.priority NULLS LAST, er.season_number, er.episode_number, er.id)
          FROM ferrex.episode_references er
          LEFT JOIN ferrex.profile_ranks($1) r ON r.id=er.id
         WHERE p.family='tvshows'
           AND coalesce(r.included,er.season_number>0 OR p.kind='tv.season')
           AND ((p.kind='tv.series' AND er.series_id=p.item)
             OR (p.kind='tv.season' AND er.season_id=p.item))
        UNION ALL
        SELECT o.child_id, o.position::bigint
          FROM ferrex.catalog_play_order o
         WHERE o.library_id=p.library AND o.parent_id=p.item
           AND p.family IN ('music','mixed_video')
           AND o.scheme = CASE
               WHEN p.kind='music.release' THEN 'album'
               WHEN p.kind='music.artist' THEN 'songs'
               WHEN p.kind='tv.season' THEN 'episode'
               WHEN p.kind='tv.series' THEN COALESCE((
                   SELECT pref.scheme FROM ferrex.catalog_play_order pref
                    WHERE pref.library_id=p.library AND pref.parent_id=p.item
                      AND pref.scheme=p.watch_order LIMIT 1
               ), 'story')
           END
         ORDER BY ord
         LIMIT $6
      ) c ON true
)
SELECT p.member AS "member!", p.library AS "library!", p.family AS "family!",
       p.child AS "item?", child.kind AS "kind?", child.available AS "available?"
  FROM expanded p
  LEFT JOIN ferrex.catalog_entries child
    ON child.library_id=p.library AND child.id=p.child
 ORDER BY p.n,p.ord,p.child
 LIMIT $6

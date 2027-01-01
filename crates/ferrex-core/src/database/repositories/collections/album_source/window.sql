-- Stable order, including ties after a batch import. Ignore unconfirmed
-- release dates and unreleased records in the release-date view.
WITH albums AS NOT MATERIALIZED (
    SELECT i.id, i.created_at,
        coalesce(i.published_on::date,
            CASE WHEN coalesce(n.notes#>>'{music,year}',n.notes#>>'{music,original_year}')
                         ~ '^[1-9][0-9]{3}$'
                 THEN make_date(coalesce(n.notes#>>'{music,year}',
                              n.notes#>>'{music,original_year}')::int,1,1)
            END) AS released
      FROM ferrex.catalog_items i
      LEFT JOIN ferrex.catalog_media_notes n ON $2::boolean
            AND n.library_id=i.library_id AND n.item_id=i.id
     WHERE i.library_id=$1 AND i.kind='music.release'
       AND EXISTS (SELECT FROM ferrex.catalog_entries e
                    WHERE e.library_id=$1 AND e.id=i.id AND e.available)
)
SELECT id AS "id!" FROM albums
 WHERE NOT $2 OR released <= CURRENT_DATE
 ORDER BY CASE WHEN $2 THEN released END DESC, created_at DESC, id
 LIMIT 40

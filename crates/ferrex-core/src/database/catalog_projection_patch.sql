-- LIMIT prevents a planner flattening the typed point seam into a library scan.
INSERT INTO catalog_index_entries(kind,media_id,library_id,title,title_key,overview,discovered_at,created_at,release_date,release_year,rating,runtime,popularity,bitrate,file_size,content_rating,resolution,genres,watch_ids,poster_iid,backdrop_iid,theme_color,available_seasons,number_of_seasons,home_release_date,generation)
SELECT s.*,$2::bigint
FROM unnest($3::text[],$4::uuid[]) q(kind,media_id)
JOIN LATERAL (
    SELECT s.* FROM catalog_index_source s
    WHERE s.kind=q.kind AND s.media_id=q.media_id AND s.library_id=$1
    LIMIT 1
) s ON true;

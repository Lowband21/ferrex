INSERT INTO catalog_index_entries
SELECT e.kind,e.media_id,e.library_id,e.title,e.title_key,e.overview,e.discovered_at,e.created_at,e.release_date,e.release_year,e.rating,e.runtime,e.popularity,e.bitrate,e.file_size,e.content_rating,e.resolution,e.genres,e.watch_ids,e.poster_iid,e.backdrop_iid,$2::bigint
FROM catalog_index_entries e WHERE e.library_id=$1 AND e.generation=$3;

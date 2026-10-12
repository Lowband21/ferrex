SELECT e.kind AS "kind!", e.media_id AS "media_id!", e.library_id AS "library_id!"
FROM catalog_index_entries e
JOIN catalog_index_ready ready ON ready.library_id=e.library_id AND ready.storage_generation=e.generation
LEFT JOIN LATERAL (
    SELECT CASE WHEN direct.completed_at IS NOT NULL OR facts.completed_count=cardinality(e.watch_ids)
                THEN 'completed' WHEN facts.started OR facts.completed_count>0 THEN 'in_progress' ELSE 'unwatched' END status,
           GREATEST(direct.completed_at,facts.last_watched) last_watched
    FROM (SELECT count(c.media_uuid) completed_count,coalesce(bool_or(p.position>0),false) started,
                 max(GREATEST(c.completed_at,p.last_watched)) last_watched
          FROM unnest(e.watch_ids) wid
          LEFT JOIN user_completed_media c ON c.user_id=$2 AND c.media_uuid=wid AND c.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
          LEFT JOIN user_watch_progress p ON p.user_id=$2 AND p.media_uuid=wid AND p.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
          WHERE $19::boolean) facts
    LEFT JOIN user_completed_media direct ON direct.user_id=$2 AND direct.media_uuid=e.media_id AND direct.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END
) w ON $19::boolean
WHERE e.library_id=ANY($1)
  AND ($3::text IS NULL OR e.kind=$3)
  AND (cardinality($4::text[])=0 OR e.genres && $4)
  AND ($5::integer IS NULL OR e.release_year BETWEEN $5 AND $6)
  AND ($7::double precision IS NULL OR e.rating::real BETWEEN $7::real AND $8::real)
  AND ($9::integer IS NULL OR e.resolution BETWEEN $9 AND $10)
  AND ($11::text IS NULL OR w.status=$11 OR ($11='recent' AND w.last_watched>=extract(epoch FROM now())::bigint-$12::bigint))
  AND ($13::text IS NULL OR ($14::boolean AND e.title_key LIKE $13) OR ($15::boolean AND lower(e.overview) LIKE $13))
ORDER BY
CASE WHEN $16::text='e.title_key' AND NOT $18::boolean THEN e.title_key END ASC NULLS LAST,
CASE WHEN $16::text='e.title_key' AND $18::boolean THEN e.title_key END DESC NULLS LAST,
CASE WHEN $16::text='e.discovered_at' AND NOT $18::boolean THEN e.discovered_at END ASC NULLS LAST,
CASE WHEN $16::text='e.discovered_at' AND $18::boolean THEN e.discovered_at END DESC NULLS LAST,
CASE WHEN $16::text='e.created_at' AND NOT $18::boolean THEN e.created_at END ASC NULLS LAST,
CASE WHEN $16::text='e.created_at' AND $18::boolean THEN e.created_at END DESC NULLS LAST,
CASE WHEN $16::text='e.release_date' AND NOT $18::boolean THEN e.release_date END ASC NULLS LAST,
CASE WHEN $16::text='e.release_date' AND $18::boolean THEN e.release_date END DESC NULLS LAST,
CASE WHEN $16::text='w.last_watched' AND NOT $18::boolean THEN w.last_watched END ASC NULLS LAST,
CASE WHEN $16::text='w.last_watched' AND $18::boolean THEN w.last_watched END DESC NULLS LAST,
CASE WHEN $16::text='e.rating' AND NOT $18::boolean THEN e.rating END ASC NULLS LAST,
CASE WHEN $16::text='e.rating' AND $18::boolean THEN e.rating END DESC NULLS LAST,
CASE WHEN $16::text='e.runtime' AND NOT $18::boolean THEN e.runtime END ASC NULLS LAST,
CASE WHEN $16::text='e.runtime' AND $18::boolean THEN e.runtime END DESC NULLS LAST,
CASE WHEN $16::text='e.popularity' AND NOT $18::boolean THEN e.popularity END ASC NULLS LAST,
CASE WHEN $16::text='e.popularity' AND $18::boolean THEN e.popularity END DESC NULLS LAST,
CASE WHEN $16::text='e.bitrate' AND NOT $18::boolean THEN e.bitrate END ASC NULLS LAST,
CASE WHEN $16::text='e.bitrate' AND $18::boolean THEN e.bitrate END DESC NULLS LAST,
CASE WHEN $16::text='e.file_size' AND NOT $18::boolean THEN e.file_size END ASC NULLS LAST,
CASE WHEN $16::text='e.file_size' AND $18::boolean THEN e.file_size END DESC NULLS LAST,
CASE WHEN $16::text='e.content_rating' AND NOT $18::boolean THEN e.content_rating END ASC NULLS LAST,
CASE WHEN $16::text='e.content_rating' AND $18::boolean THEN e.content_rating END DESC NULLS LAST,
CASE WHEN $16::text='e.resolution' AND NOT $18::boolean THEN e.resolution END ASC NULLS LAST,
CASE WHEN $16::text='e.resolution' AND $18::boolean THEN e.resolution END DESC NULLS LAST,
CASE WHEN $17::text='e.title_key' AND NOT $18::boolean THEN e.title_key END ASC NULLS LAST,
CASE WHEN $17::text='e.title_key' AND $18::boolean THEN e.title_key END DESC NULLS LAST,
CASE WHEN $17::text='e.discovered_at' AND NOT $18::boolean THEN e.discovered_at END ASC NULLS LAST,
CASE WHEN $17::text='e.discovered_at' AND $18::boolean THEN e.discovered_at END DESC NULLS LAST,
CASE WHEN $17::text='e.created_at' AND NOT $18::boolean THEN e.created_at END ASC NULLS LAST,
CASE WHEN $17::text='e.created_at' AND $18::boolean THEN e.created_at END DESC NULLS LAST,
CASE WHEN $17::text='e.release_date' AND NOT $18::boolean THEN e.release_date END ASC NULLS LAST,
CASE WHEN $17::text='e.release_date' AND $18::boolean THEN e.release_date END DESC NULLS LAST,
CASE WHEN $17::text='w.last_watched' AND NOT $18::boolean THEN w.last_watched END ASC NULLS LAST,
CASE WHEN $17::text='w.last_watched' AND $18::boolean THEN w.last_watched END DESC NULLS LAST,
CASE WHEN $17::text='e.rating' AND NOT $18::boolean THEN e.rating END ASC NULLS LAST,
CASE WHEN $17::text='e.rating' AND $18::boolean THEN e.rating END DESC NULLS LAST,
CASE WHEN $17::text='e.runtime' AND NOT $18::boolean THEN e.runtime END ASC NULLS LAST,
CASE WHEN $17::text='e.runtime' AND $18::boolean THEN e.runtime END DESC NULLS LAST,
CASE WHEN $17::text='e.popularity' AND NOT $18::boolean THEN e.popularity END ASC NULLS LAST,
CASE WHEN $17::text='e.popularity' AND $18::boolean THEN e.popularity END DESC NULLS LAST,
CASE WHEN $17::text='e.bitrate' AND NOT $18::boolean THEN e.bitrate END ASC NULLS LAST,
CASE WHEN $17::text='e.bitrate' AND $18::boolean THEN e.bitrate END DESC NULLS LAST,
CASE WHEN $17::text='e.file_size' AND NOT $18::boolean THEN e.file_size END ASC NULLS LAST,
CASE WHEN $17::text='e.file_size' AND $18::boolean THEN e.file_size END DESC NULLS LAST,
CASE WHEN $17::text='e.content_rating' AND NOT $18::boolean THEN e.content_rating END ASC NULLS LAST,
CASE WHEN $17::text='e.content_rating' AND $18::boolean THEN e.content_rating END DESC NULLS LAST,
CASE WHEN $17::text='e.resolution' AND NOT $18::boolean THEN e.resolution END ASC NULLS LAST,
CASE WHEN $17::text='e.resolution' AND $18::boolean THEN e.resolution END DESC NULLS LAST,
e.kind,e.media_id,e.library_id
LIMIT 100001

SELECT e.kind AS "kind!", e.media_id AS "media_id!", e.library_id AS "library_id!",
    selected.value AS "sort_value?"
FROM catalog_index_entries e
JOIN catalog_index_ready ready ON ready.library_id=e.library_id AND ready.storage_generation=e.generation
-- The stored lowercase key also powers full-title search. Skip exactly one
-- article for ordering and its initial, only if another word follows it.
CROSS JOIN LATERAL (
    SELECT CASE WHEN starts_with(e.title_key, 'the')
        THEN regexp_replace(e.title_key, '^the\s+(?=\S)', '')
        ELSE e.title_key END AS title
) alphabetical
CROSS JOIN LATERAL (
    SELECT upper(btrim(coalesce(e.content_rating, ''), E' \t\n\r\013\014') COLLATE "C") AS label
) rating
CROSS JOIN LATERAL (
    SELECT CASE
        WHEN rating.label IN ('', 'NR', 'NOT RATED', 'UNRATED') THEN 'UNRATED'
        WHEN rating.label = ANY($21::text[]) THEN rating.label
        ELSE 'OTHER'
    END AS label
) parental
LEFT JOIN LATERAL (
    SELECT CASE WHEN ctx.global_watch_ready THEN coalesce(g.watched,false)
                ELSE direct.completed_at IS NOT NULL OR facts.completed_count=cardinality(e.watch_ids) END completed,
           CASE WHEN ctx.global_watch_ready THEN facts.ordinary_partial
                ELSE direct.completed_at IS NULL AND facts.completed_count<cardinality(e.watch_ids) AND (facts.started OR facts.completed_count>0) END in_progress,
           CASE WHEN ctx.global_watch_ready THEN NOT coalesce(g.any_watched,false) AND NOT facts.ordinary_partial
                ELSE direct.completed_at IS NULL AND cardinality(e.watch_ids)>0 AND NOT facts.started AND facts.completed_count=0 END unwatched,
           CASE WHEN ctx.global_watch_ready THEN g.last_completed_at ELSE GREATEST(direct.completed_at,facts.last_watched) END last_watched
    FROM (SELECT count(c.media_uuid) completed_count,coalesce(bool_or(p.position>0),false) started,
                 (coalesce(bool_or(p.position>0 AND c.media_uuid IS NULL),false) OR (e.kind='series' AND count(c.media_uuid)>0 AND count(c.media_uuid)<cardinality(e.watch_ids))) ordinary_partial,
                 max(GREATEST(c.completed_at,p.last_watched)) last_watched
          FROM unnest(e.watch_ids) wid
          LEFT JOIN user_completed_media c ON c.user_id=$2 AND c.media_uuid=wid AND c.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
          LEFT JOIN user_watch_progress p ON p.user_id=$2 AND p.media_uuid=wid AND p.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
            AND ferrex.watch_source_current(p.ending_file_id,p.ending_source_revision)
          WHERE $19::boolean) facts
    LEFT JOIN user_completed_media direct ON direct.user_id=$2 AND direct.media_uuid=e.media_id AND direct.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END
    JOIN catalog_index_watch_sequence ctx ON ctx.account_id=$2
    LEFT JOIN LATERAL (
        SELECT bool_and(coalesce(state.is_watched,false)) watched,bool_or(coalesce(state.is_watched,false)) any_watched,max(state.last_completed_at) last_completed_at
        FROM (SELECT DISTINCT CASE
          WHEN e.kind='movie' THEN ferrex.film_watch_key(mr.tmdb_id,mr.local_watch_id)
          WHEN e.kind='series' AND er.season_number>=0 AND er.episode_number>=0
            THEN ferrex.episode_watch_key(er.tmdb_series_id,ws.local_watch_id,er.season_number,er.episode_number)
          END canonical_key
          FROM unnest(e.watch_ids) wid
          LEFT JOIN movie_references mr ON e.kind='movie' AND mr.id=wid AND mr.library_id=e.library_id
          LEFT JOIN episode_references er ON e.kind='series' AND er.id=wid AND er.series_id=e.media_id
          LEFT JOIN series ws ON ws.id=er.series_id AND ws.library_id=e.library_id
        ) keys LEFT JOIN user_global_watch_state state ON state.owner_id=$2 AND state.canonical_media_key=keys.canonical_key
        WHERE ctx.global_watch_ready AND $19::boolean
    ) g ON true
) w ON $19::boolean
-- A single scalar from the very same row as the primary sort. Keep labels,
-- ranges and formatting out of the sort and out of the identity proof.
CROSS JOIN LATERAL (
    SELECT CASE $16::text
        WHEN 'e.title_key' THEN ascii(left(alphabetical.title, 1))
        WHEN 'e.discovered_at' THEN CASE WHEN isfinite(e.discovered_at)
            THEN floor(extract(epoch FROM e.discovered_at) * 1000)::bigint END
        WHEN 'e.created_at' THEN CASE WHEN isfinite(e.created_at)
            THEN floor(extract(epoch FROM e.created_at) * 1000)::bigint END
        WHEN 'e.release_date' THEN CASE WHEN e.release_date BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'
            THEN (e.release_date - DATE '1970-01-01')::bigint * 86400000 END
        WHEN 'w.last_watched' THEN w.last_watched
        WHEN 'e.rating' THEN CASE WHEN e.rating BETWEEN 0 AND 10 THEN floor(e.rating * 1000)::bigint END
        WHEN 'e.runtime' THEN e.runtime
        WHEN 'e.popularity' THEN CASE WHEN e.popularity >= 0 AND e.popularity < 9e15
            THEN floor(e.popularity * 1000)::bigint END
        WHEN 'e.bitrate' THEN e.bitrate
        WHEN 'e.file_size' THEN e.file_size
        WHEN 'e.content_rating' THEN CASE parental.label WHEN 'UNRATED' THEN -1 WHEN 'OTHER' THEN 0
            ELSE array_position($21, parental.label) END
        WHEN 'e.resolution' THEN e.resolution
    END AS value
) selected
WHERE e.library_id=ANY($1)
  AND ($3::text IS NULL OR e.kind=$3)
  AND (cardinality($4::text[])=0 OR e.genres && $4)
  AND (cardinality($20::text[])=0 OR parental.label=ANY($20))
  AND ($5::integer IS NULL OR e.release_year BETWEEN $5 AND $6)
  AND ($7::double precision IS NULL OR e.rating::real BETWEEN $7::real AND $8::real)
  AND ($9::integer IS NULL OR e.resolution BETWEEN $9 AND $10)
  AND ($11::text IS NULL OR ($11='completed' AND w.completed) OR ($11='in_progress' AND w.in_progress) OR ($11='unwatched' AND w.unwatched) OR ($11='recent' AND w.last_watched/1000>=extract(epoch FROM now())::bigint-$12::bigint))
  AND ($13::text IS NULL OR ($14::boolean AND e.title_key LIKE $13) OR ($15::boolean AND lower(e.overview) LIKE $13))
ORDER BY
CASE WHEN $16::text='e.title_key' AND NOT $18::boolean THEN alphabetical.title END ASC NULLS LAST,
CASE WHEN $16::text='e.title_key' AND $18::boolean THEN alphabetical.title END DESC NULLS LAST,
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
CASE WHEN $16::text='e.content_rating' THEN
    CASE parental.label WHEN 'UNRATED' THEN 2 WHEN 'OTHER' THEN 1 ELSE 0 END END ASC,
CASE WHEN $16::text='e.content_rating' AND NOT $18::boolean THEN array_position($21, parental.label) END ASC NULLS LAST,
CASE WHEN $16::text='e.content_rating' AND $18::boolean THEN array_position($21, parental.label) END DESC NULLS LAST,
CASE WHEN $16::text='e.resolution' AND NOT $18::boolean THEN e.resolution END ASC NULLS LAST,
CASE WHEN $16::text='e.resolution' AND $18::boolean THEN e.resolution END DESC NULLS LAST,
CASE WHEN $17::text='e.title_key' AND NOT $18::boolean THEN alphabetical.title END ASC NULLS LAST,
CASE WHEN $17::text='e.title_key' AND $18::boolean THEN alphabetical.title END DESC NULLS LAST,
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
CASE WHEN $17::text='e.content_rating' THEN
    CASE parental.label WHEN 'UNRATED' THEN 2 WHEN 'OTHER' THEN 1 ELSE 0 END END ASC,
CASE WHEN $17::text='e.content_rating' AND NOT $18::boolean THEN array_position($21, parental.label) END ASC NULLS LAST,
CASE WHEN $17::text='e.content_rating' AND $18::boolean THEN array_position($21, parental.label) END DESC NULLS LAST,
CASE WHEN $17::text='e.resolution' AND NOT $18::boolean THEN e.resolution END ASC NULLS LAST,
CASE WHEN $17::text='e.resolution' AND $18::boolean THEN e.resolution END DESC NULLS LAST,
e.kind,e.media_id,e.library_id
LIMIT 100001

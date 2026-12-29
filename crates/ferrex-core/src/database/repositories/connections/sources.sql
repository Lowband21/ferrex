-- Physical presence and ownership come before metadata, popularity or ranks.
-- Do not expand a series into credits on episodes where someone never appeared.
WITH episodes AS MATERIALIZED (
    SELECT e.id, e.series_id, e.season_id, s.library_id, s.title,
           e.season_number, e.episode_number, s.tmdb_id
    FROM episode_references e JOIN series s ON s.id=e.series_id
    JOIN libraries l ON l.id=s.library_id AND l.enabled AND l.library_type='tvshows'
    JOIN season_references r ON r.id=e.season_id AND r.series_id=s.id
        AND r.library_id=s.library_id AND r.season_number=e.season_number
        AND r.tmdb_series_id IS NOT DISTINCT FROM e.tmdb_series_id
        AND (e.tmdb_series_id=s.tmdb_id OR (e.tmdb_series_id IS NULL AND s.local_watch_id>0))
    JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id
        AND f.media_type='episode'
    WHERE s.library_id=ANY($1::uuid[]) AND (f.is_available AND f.tombstoned_at IS NULL OR EXISTS (
        SELECT 1 FROM episode_file_memberships x JOIN media_files a ON a.id=x.file_id
        WHERE x.episode_id=e.id AND a.library_id=s.library_id AND a.media_type='episode'
          AND a.is_available AND a.tombstoned_at IS NULL
    ))
      AND (f.media_id=e.id OR EXISTS (
        SELECT 1 FROM episode_file_memberships m
        WHERE m.file_id=e.file_id AND m.episode_id=e.id
    ))
), visible AS (
    SELECT 'movie'::text kind, m.id, m.library_id, NULL::uuid series_id,
           NULL::uuid season_id, m.title::text title, m.tmdb_id,
           NULL::smallint sn, NULL::smallint en,
           CASE WHEN m.tmdb_id>0 THEN 'movie:'||m.tmdb_id END identity,
           d.release_date released,d.runtime, d.overview, d.primary_poster_image_id poster,
           d.collection_id::text franchise,
           catalog_index_number(f.technical_metadata->>'duration') seconds
    FROM movie_references m JOIN media_files f ON f.id=m.file_id
        AND f.media_id=m.id AND f.library_id=m.library_id AND f.media_type='movie'
    JOIN libraries l ON l.id=m.library_id AND l.enabled AND l.library_type='movies'
    LEFT JOIN movie_metadata d ON d.movie_id=m.id
    WHERE (d.tmdb_id IS NULL OR d.tmdb_id=m.tmdb_id) AND m.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
    UNION ALL
    SELECT 'series', s.id, s.library_id, NULL, NULL, s.title, s.tmdb_id,NULL,NULL,
           CASE WHEN s.tmdb_id>0 THEN 'series:'||s.tmdb_id END,
           d.first_air_date, NULL, d.overview, d.primary_poster_image_id, NULL, NULL
    FROM series s LEFT JOIN series_metadata d ON d.series_id=s.id
    WHERE (d.tmdb_id IS NULL OR d.tmdb_id=s.tmdb_id) AND s.library_id=ANY($1) AND EXISTS (SELECT 1 FROM episodes e WHERE e.series_id=s.id)
    UNION ALL
    SELECT 'episode', e.id, e.library_id, e.series_id, e.season_id,
           e.title || ' · S' || e.season_number || ' E' || e.episode_number ||
             COALESCE(' · '||NULLIF(d.name,''),''),
           d.tmdb_id, e.season_number,e.episode_number, CASE WHEN e.tmdb_id>0 THEN
             'episode:'||e.tmdb_id||':'||e.season_number||':'||e.episode_number END,
           d.air_date, d.runtime, NULL, d.primary_thumbnail_image_id, NULL, NULL
    FROM episodes e LEFT JOIN episode_metadata d ON d.episode_id=e.id
    WHERE (d.series_tmdb_id IS NULL OR d.series_tmdb_id=e.tmdb_id)
      AND (d.season_number IS NULL OR d.season_number=e.season_number)
      AND (d.episode_number IS NULL OR d.episode_number=e.episode_number)
)
SELECT v.kind AS "kind!", v.id AS "id!", v.library_id AS "library_id!",
       v.series_id AS "series_id?", v.season_id AS "season_id?",
       v.identity AS "identity?", left(v.title,200) AS "title!",
       extract(year FROM coalesce(catalog_index_date(coalesce(meta.release_date,
         meta.first_air_date,meta.air_date)),v.released))::int AS "year?",
       CASE WHEN v.seconds>0 THEN ceil(v.seconds / 60)
            ELSE coalesce(catalog_index_number(meta.runtime),v.runtime) END AS "minutes?",
       COALESCE(catalog_index_uuid(meta.primary_poster_iid),catalog_index_uuid(meta.primary_still_iid),v.poster) AS "poster?",
       COALESCE(meta.collection->>'id',v.franchise) AS "franchise?",
       CASE WHEN v.kind='episode' THEN '' ELSE
           left(coalesce(meta.overview,v.overview,''),2000) END AS "overview!",
       -- Use a stable subset even when the provider reorders more than 80 labels.
       CASE WHEN jsonb_typeof(meta.genres)='array' THEN
           ARRAY(SELECT DISTINCT (value->>'name') COLLATE "C" FROM jsonb_array_elements(meta.genres)
                 WHERE value->>'name' IS NOT NULL ORDER BY 1 LIMIT 80)
           WHEN v.kind='movie' THEN ARRAY(
               SELECT DISTINCT name COLLATE "C" FROM movie_genres
               WHERE movie_id=v.id ORDER BY 1 LIMIT 80)
           WHEN v.kind='series' THEN ARRAY(
               SELECT DISTINCT name COLLATE "C" FROM series_genres
               WHERE series_id=v.id ORDER BY 1 LIMIT 80)
           ELSE ARRAY[]::text[] END AS "genres!",
       CASE WHEN jsonb_typeof(meta.keywords)='array' THEN
           ARRAY(SELECT DISTINCT (value->>'name') COLLATE "C" FROM jsonb_array_elements(meta.keywords)
                 WHERE value->>'name' IS NOT NULL ORDER BY 1 LIMIT 80)
           WHEN v.kind='movie' THEN ARRAY(
               SELECT DISTINCT name COLLATE "C" FROM movie_keywords
               WHERE movie_id=v.id ORDER BY 1 LIMIT 80)
           WHEN v.kind='series' THEN ARRAY(
               SELECT DISTINCT name COLLATE "C" FROM series_keywords
               WHERE series_id=v.id ORDER BY 1 LIMIT 80)
           ELSE ARRAY[]::text[] END AS "keywords!",
       credits.entries AS "entries?: Json<Vec<catalog::CreditInput>>",
       CASE WHEN credits.entries IS NULL AND snap.media_id IS NOT NULL
            THEN jsonb_build_array(snap.payload->'cast',snap.payload->'crew',snap.payload->'guest_stars')
       END AS "previous?"
FROM visible v
LEFT JOIN media_metadata_snapshots snap ON snap.media_kind=v.kind AND snap.media_id=v.id
LEFT JOIN LATERAL jsonb_to_record(snap.payload) AS meta(
    release_date text,first_air_date text,air_date text,runtime text,primary_poster_iid text,primary_still_iid text,
    collection jsonb,overview text,genres jsonb,keywords jsonb
) ON true
LEFT JOIN LATERAL (
    -- These ordered tuples are consumed once. Avoid normalizing two
    -- intermediate JSONB values before sending each credit to the index.
    SELECT json_agg(json_build_array(p.tmdb_id,left(p.name,120),c.job,c.billing)
           ORDER BY c.billing NULLS LAST,p.tmdb_id,c.job) entries
    FROM (
        SELECT person_id,person_tmdb_id,
            CASE credit_kind WHEN 'cast' THEN 'Cast'
                WHEN 'guest_stars' THEN 'Guest cast' ELSE job END job, order_index billing
        FROM media_credit_entries WHERE media_kind=v.kind AND media_id=v.id
            AND snap.media_id IS NOT NULL
        UNION ALL
        SELECT person_id,person_tmdb_id,'Cast',order_index FROM movie_cast
        WHERE snap.media_id IS NULL AND v.kind='movie' AND movie_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,job,NULL FROM movie_crew
        WHERE snap.media_id IS NULL AND v.kind='movie' AND movie_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,'Cast',order_index FROM series_cast
        WHERE snap.media_id IS NULL AND v.kind='series' AND series_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,job,NULL FROM series_crew
        WHERE snap.media_id IS NULL AND v.kind='series' AND series_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,'Cast',order_index FROM episode_cast
        WHERE snap.media_id IS NULL AND v.kind='episode' AND episode_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,'Guest cast',order_index FROM episode_guest_stars
        WHERE snap.media_id IS NULL AND v.kind='episode' AND episode_id=v.id
        UNION ALL
        SELECT person_id,person_tmdb_id,job,NULL FROM episode_crew
        WHERE snap.media_id IS NULL AND v.kind='episode' AND episode_id=v.id
    ) c
    -- A credit identifies at most one person. Keep this a single lookup
    -- even when PostgreSQL expects a large cast for every title.
    CROSS JOIN LATERAL (
        SELECT tmdb_id, name FROM persons
        WHERE id=c.person_id AND tmdb_id=c.person_tmdb_id AND tmdb_id>0
        LIMIT 1
    ) p
    WHERE c.job IS NOT NULL
) credits ON true
-- Do not fall back to old credit tables when a provider correction leaves
-- a snapshot for a different title or episode.
WHERE (v.tmdb_id IS NULL OR snap.media_id IS NULL OR snap.tmdb_id=v.tmdb_id)
  AND (snap.payload->>'id' IS NULL OR snap.payload->>'id'=snap.tmdb_id::text)
  AND (v.kind<>'episode' OR (
      (snap.payload->>'episode_number' IS NULL OR snap.payload->>'episode_number'=v.en::text)
      AND (snap.payload->>'season_number' IS NULL OR snap.payload->>'season_number'=v.sn::text)
  ))

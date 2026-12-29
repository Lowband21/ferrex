-- A single write supplies one target and an optional file hint. A read
-- supplies a bounded window of targets without a hint or cleanup arrays.
WITH target AS MATERIALIZED (
    SELECT (v.ordinal-1)::integer AS slot, v.raw_id, COALESCE(f.media_id,v.raw_id) AS logical_id,
        COALESCE(f.media_type::text,NULLIF(v.kind,''),
            CASE WHEN EXISTS(SELECT 1 FROM movie_references WHERE id=v.raw_id) THEN 'movie'
                 WHEN EXISTS(SELECT 1 FROM episode_references WHERE id=v.raw_id) THEN 'episode' END) AS kind,
        f.id IS NOT NULL AS is_alias, f.is_available AS input_available
    FROM unnest($1::uuid[],$2::text[]) WITH ORDINALITY AS v(raw_id,kind,ordinal)
    LEFT JOIN media_files f ON f.id=v.raw_id
), inputs AS MATERIALIZED (
    SELECT t.* FROM target t
    UNION ALL
    SELECT 1,$3::uuid,CASE
            WHEN t.kind='episode' AND f.media_type='episode'
                AND EXISTS (SELECT 1 FROM episode_file_memberships m
                    WHERE m.file_id=f.id AND m.episode_id=t.logical_id)
                THEN t.logical_id
            ELSE COALESCE(f.media_id,$3) END,COALESCE(f.media_type::text,t.kind),
        f.id IS NOT NULL,f.is_available
    FROM target t LEFT JOIN media_files f ON f.id=$3
    WHERE $3::uuid IS NOT NULL AND $3<>t.raw_id AND $3<>t.logical_id
), ownership AS MATERIALIZED (
    SELECT i.*, er.tmdb_series_id,er.season_number,er.episode_number,
        mr.tmdb_id AS tmdb_movie_id, es.tmdb_id AS resolved_series_id,
        COALESCE(mr.local_watch_id,es.local_watch_id) AS local_watch_id,
        COALESCE(eps.series_id=es.id AND eps.library_id=es.library_id
            AND eps.season_number=er.season_number AND eps.tmdb_series_id IS NOT DISTINCT FROM er.tmdb_series_id,false) AS episode_identity_consistent,
        COALESCE((NOT i.is_alias OR i.input_available) AND CASE i.kind
            WHEN 'movie' THEN mr.id IS NOT NULL AND mr.library_id=ANY($4::uuid[])
                AND cf.id=mr.file_id AND cf.media_id=mr.id AND cf.media_type='movie'
                AND cf.library_id=mr.library_id AND cf.is_available
                AND (NOT i.is_alias OR cf.id=i.raw_id)
            WHEN 'episode' THEN er.id IS NOT NULL AND es.library_id=ANY($4::uuid[])
                AND cf.id=er.file_id AND (cf.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=cf.id AND m.episode_id=er.id)) AND cf.media_type='episode'
                AND cf.library_id=es.library_id AND cf.is_available
                AND (NOT i.is_alias OR cf.id=i.raw_id)
            WHEN 'series' THEN sr.id IS NOT NULL AND sr.library_id=ANY($4::uuid[])
            WHEN 'season' THEN se.id IS NOT NULL AND se.library_id=ANY($4::uuid[])
                AND se.library_id=ss.library_id
            ELSE false END,false) AS owned
    FROM inputs i
    LEFT JOIN movie_references mr ON i.kind='movie' AND mr.id=i.logical_id
    LEFT JOIN episode_references er ON i.kind='episode' AND er.id=i.logical_id
    LEFT JOIN series es ON es.id=er.series_id
    LEFT JOIN season_references eps ON eps.id=er.season_id
    LEFT JOIN series sr ON i.kind='series' AND sr.id=i.logical_id
    LEFT JOIN season_references se ON i.kind='season' AND se.id=i.logical_id
    LEFT JOIN series ss ON ss.id=se.series_id
    LEFT JOIN media_files cf ON cf.id=COALESCE(mr.file_id,er.file_id)
), cleanup AS MATERIALIZED (
    SELECT i.slot,c.id FROM ownership i CROSS JOIN LATERAL (
        SELECT i.logical_id AS id
        UNION ALL
        SELECT f.id FROM media_files f WHERE f.media_id=i.logical_id AND f.id<>i.logical_id
        LIMIT $6::bigint
    ) c WHERE i.owned
)
SELECT i.slot AS "slot!",i.logical_id AS "logical_id!",i.kind AS "kind?",i.is_alias AS "is_alias!",i.owned AS "owned!",
    EXISTS(SELECT 1 FROM media_files f WHERE f.id=i.logical_id
        AND (f.media_id<>i.logical_id OR f.media_type::text<>i.kind))
    OR EXISTS(
        SELECT 1 FROM cleanup c JOIN movie_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'movie')
        UNION ALL SELECT 1 FROM cleanup c JOIN episode_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'episode')
        UNION ALL SELECT 1 FROM cleanup c JOIN series r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'series')
        UNION ALL SELECT 1 FROM cleanup c JOIN season_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'season')
    ) AS "ambiguous!",
    (SELECT count(*) FROM cleanup c WHERE c.slot=i.slot)>$5::bigint AS "overflow!",
    CASE WHEN NOT $7::boolean AND i.slot=0 AND i.owned
        AND (SELECT count(*) FROM cleanup c WHERE c.slot=i.slot)<=$5::bigint
        THEN ARRAY(SELECT c.id FROM cleanup c WHERE c.slot=i.slot)
        ELSE NULL::uuid[] END AS "cleanup_ids?",
    i.tmdb_series_id AS "tmdb_series_id?",i.tmdb_movie_id AS "tmdb_movie_id?",
    i.local_watch_id AS "local_watch_id?",
    i.resolved_series_id AS "resolved_series_id?",i.season_number AS "season_number?",
    i.episode_number AS "episode_number?",i.episode_identity_consistent AS "episode_identity_consistent!",
    CASE WHEN $7 AND i.owned AND i.raw_id=i.logical_id THEN
        CASE i.kind WHEN 'movie' THEN
           (SELECT COALESCE(mm.title,mr.title) FROM movie_references mr
            LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id WHERE mr.id=i.logical_id LIMIT 1)
        WHEN 'episode' THEN
           (SELECT COALESCE(em.name,'Episode '||er.episode_number::text) FROM episode_references er
            LEFT JOIN episode_metadata em ON em.episode_id=er.id WHERE er.id=i.logical_id LIMIT 1)
        END
    END AS "title?"
FROM ownership i ORDER BY i.slot

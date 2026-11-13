-- Set-based Continue identity/target eligibility. No summary or rich metadata.
-- $1 account, $2 permitted libraries, $3 position, $4 ratio, $5 remaining,
-- $6 completion: all thresholds are captured from WatchResumePolicy once.
-- Issuance/revision alone is not viewing evidence. Rebinding clears event_sequence,
-- but acknowledged duration, positive position or completion survive. Keep unknown-
-- duration observed origins without treating a fresh zero-position Begin as playback.
WITH observed_origins AS (
    SELECT canonical_media_key,bool_or(channel_id IS NULL) direct
    FROM watch_viewings
    WHERE owner_id=$1 AND progress_policy='ordinary' AND (event_sequence IS NOT NULL OR duration_ms IS NOT NULL OR position_ms > 0 OR completion_recorded)
    GROUP BY canonical_media_key
), permitted AS (
    SELECT e.kind,e.media_id,e.library_id
    FROM catalog_index_entries e
    JOIN catalog_index_ready r
      ON r.library_id=e.library_id AND r.storage_generation=e.generation
    WHERE e.library_id=ANY($2::uuid[])
), movie_aliases AS (
    SELECT mr.id media_id,mr.library_id,w.position,w.duration,w.last_watched,
           true logical,w.media_uuid alias_id
    FROM user_watch_progress w
    JOIN movie_references mr ON mr.id=w.media_uuid
    JOIN media_files f ON f.id=mr.file_id AND f.media_id=mr.id
      AND f.library_id=mr.library_id AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    LEFT JOIN observed_origins o ON o.canonical_media_key=concat('v1:tmdb:movie:',mr.tmdb_id)
    WHERE w.user_id=$1 AND w.media_type=0 AND coalesce(o.direct,true)
    UNION ALL
    SELECT mr.id,mr.library_id,w.position,w.duration,w.last_watched,
           false,w.media_uuid
    FROM user_watch_progress w
    JOIN media_files f ON f.id=w.media_uuid AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN movie_references mr ON mr.file_id=f.id AND mr.id=f.media_id
      AND mr.library_id=f.library_id
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    LEFT JOIN observed_origins o ON o.canonical_media_key=concat('v1:tmdb:movie:',mr.tmdb_id)
    WHERE w.user_id=$1 AND w.media_type=0 AND coalesce(o.direct,true)
), movie_latest AS (
    SELECT DISTINCT ON (media_id,library_id) * FROM movie_aliases
    ORDER BY media_id,library_id,last_watched DESC,logical DESC,alias_id
), episode_history AS (
    SELECT er.series_id,er.id episode_id,s.library_id,er.file_id,
           er.discovered_at,ues.position,ues.duration,ues.last_watched,
           ues.is_completed,coalesce(o.direct,true) ordinary_continue
    FROM user_episode_state ues
    JOIN episode_references er ON er.tmdb_series_id=ues.tmdb_series_id
      AND er.season_number=ues.season_number
      AND er.episode_number=ues.episode_number
    JOIN series s ON s.id=er.series_id
    JOIN season_references sr ON sr.id=er.season_id
      AND sr.series_id=s.id AND sr.library_id=s.library_id
      AND sr.season_number=er.season_number AND sr.tmdb_series_id=er.tmdb_series_id
    JOIN permitted p ON p.kind='series' AND p.media_id=s.id
      AND p.library_id=s.library_id
    LEFT JOIN observed_origins o ON o.canonical_media_key=concat('v1:tmdb:episode:',ues.tmdb_series_id,':',ues.season_number,':',ues.episode_number)
    WHERE ues.user_id=$1
), series_activity AS (
    SELECT series_id,library_id,bool_or(is_completed) has_completed,
      bool_or(ordinary_continue) ordinary_continue,
      max(last_watched) FILTER (WHERE is_completed OR (
        duration>0 AND duration<'Infinity'::real
        AND position>=0 AND position<'Infinity'::real AND (
          position/nullif(duration,0)>=$6::real OR (
            position>=$3::real AND position/nullif(duration,0)>=$4::real
            AND duration-position>=$5::real
            AND position/nullif(duration,0)<$6::real)))) last_watched
    FROM episode_history GROUP BY series_id,library_id
), resume_ranked AS (
    SELECT h.*,row_number() OVER (PARTITION BY h.series_id,h.library_id
      ORDER BY h.last_watched DESC,h.discovered_at,h.episode_id) ranking
    FROM episode_history h
    JOIN media_files f ON f.id=h.file_id AND f.library_id=h.library_id
      AND f.media_id=h.episode_id AND f.media_type='episode'
      AND f.is_available AND f.tombstoned_at IS NULL
    WHERE NOT h.is_completed AND h.duration>0
      AND h.duration<'Infinity'::real AND h.position<'Infinity'::real
      AND h.position>=$3::real
      AND h.position/nullif(h.duration,0)>=$4::real
      AND h.duration-h.position>=$5::real
      AND h.position/nullif(h.duration,0)<$6::real
), next_ranked AS (
    SELECT er.series_id,s.library_id,er.id episode_id,
      row_number() OVER (PARTITION BY er.series_id,s.library_id
        ORDER BY er.season_number,er.episode_number,er.discovered_at,er.id) ranking
    FROM series_activity a
    JOIN series s ON s.id=a.series_id AND s.library_id=a.library_id
    JOIN episode_references er ON er.series_id=s.id
    JOIN season_references sr ON sr.id=er.season_id
      AND sr.series_id=s.id AND sr.library_id=s.library_id
      AND sr.season_number=er.season_number AND sr.tmdb_series_id=er.tmdb_series_id
    JOIN media_files f ON f.id=er.file_id AND f.media_id=er.id
      AND f.library_id=s.library_id AND f.media_type='episode'
      AND f.is_available AND f.tombstoned_at IS NULL
    LEFT JOIN user_episode_state ues ON ues.user_id=$1
      AND ues.tmdb_series_id=er.tmdb_series_id
      AND ues.season_number=er.season_number
      AND ues.episode_number=er.episode_number
    WHERE a.has_completed AND ues.is_completed IS DISTINCT FROM true
), continue_items AS (
    SELECT 'movie'::text kind,media_id,library_id,media_id target_id,
      true resume,position,duration,last_watched
    FROM movie_latest
    WHERE duration>0 AND duration<'Infinity'::real
      AND position<'Infinity'::real AND position>=$3::real
      AND position/nullif(duration,0)>=$4::real
      AND duration-position>=$5::real
      AND position/nullif(duration,0)<$6::real
    UNION ALL
    SELECT 'series',a.series_id,a.library_id,
      coalesce(r.episode_id,n.episode_id),r.episode_id IS NOT NULL,
      coalesce(r.position,0)::real,coalesce(r.duration,0)::real,a.last_watched
    FROM series_activity a
    LEFT JOIN resume_ranked r ON r.series_id=a.series_id
      AND r.library_id=a.library_id AND r.ranking=1
    LEFT JOIN next_ranked n ON n.series_id=a.series_id
      AND n.library_id=a.library_id AND n.ranking=1
    -- Participation belongs to the series: a direct completed episode can
    -- nominate its unseen Next Up target even when later history came from a channel.
    WHERE a.ordinary_continue AND a.last_watched IS NOT NULL
      AND coalesce(r.episode_id,n.episode_id) IS NOT NULL
)

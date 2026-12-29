-- Set-based Continue identity/target eligibility. No summary or rich metadata.
-- $1 account, $2 permitted libraries, $3 position, $4 ratio, $5 remaining,
-- $6 completion: all thresholds are captured from WatchResumePolicy once.
WITH permitted AS (
    SELECT e.kind,e.media_id,e.library_id
    FROM catalog_index_entries e
    JOIN catalog_index_ready r
      ON r.library_id=e.library_id AND r.storage_generation=e.generation
    WHERE e.library_id=ANY($2::uuid[])
), movie_aliases AS (
    SELECT mr.id media_id,mr.library_id,w.position,w.duration,w.last_watched,
           true logical,w.media_uuid alias_id,w.ending_file_id
    FROM user_resume_movies w
    JOIN movie_references mr ON mr.id=w.media_uuid
    JOIN media_files f ON f.id=mr.file_id AND f.media_id=mr.id
      AND f.library_id=mr.library_id AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    WHERE w.user_id=$1 AND w.media_type=0
      AND (w.ending_file_id IS NULL OR w.ending_file_id=f.id)
      AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
    UNION ALL
    SELECT mr.id,mr.library_id,w.position,w.duration,w.last_watched,
           false,w.media_uuid,w.ending_file_id
    FROM user_resume_movies w
    JOIN media_files f ON f.id=w.media_uuid AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN movie_references mr ON mr.file_id=f.id AND mr.id=f.media_id
      AND mr.library_id=f.library_id
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    WHERE w.user_id=$1 AND w.media_type=0
      AND (w.ending_file_id IS NULL OR w.ending_file_id=f.id)
      AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
), movie_latest AS (
    SELECT DISTINCT ON (media_id,library_id) * FROM movie_aliases
    ORDER BY media_id,library_id,last_watched DESC,logical DESC,alias_id
), continue_items AS (
    SELECT 'movie'::text kind,media_id,library_id,media_id target_id,
      true resume,position,duration,last_watched
    FROM movie_latest
    WHERE ferrex.can_resume_watch(position,duration,ending_file_id IS NOT NULL,$3,$4,$5,$6)
    UNION ALL
    SELECT 'series',target.series_id,target.library_id,target.episode_id,
           target.is_resume,target.elapsed,target.runtime,target.last_watched
    FROM ferrex.continue_episodes($1,$2,$3,$4,$5,$6) target
    JOIN permitted p ON p.kind='series' AND p.media_id=target.series_id
      AND p.library_id=target.library_id
)

SELECT id AS "id!",tmdb_series_id AS "tmdb_series_id?",season_number AS "season_number!",episode_number AS "episode_number!",
       position AS "position!",duration AS "duration!",is_completed AS "is_completed!",
       included AS "included!"
  FROM (
    SELECT DISTINCT ON (er.season_number,er.episode_number)
           er.id,er.tmdb_series_id,er.season_number,er.episode_number,ranked.priority,
           coalesce(ranked.included,er.season_number>0) AS included,
           coalesce(w.position,lp.position,0)::real AS position,coalesce(w.duration,lp.duration,0)::real AS duration,
           coalesce(shared.is_watched,w.is_completed,lp.is_completed,false) AS is_completed
      FROM episode_references er
      JOIN series s ON s.id=er.series_id
      JOIN media_files f ON f.id=er.file_id
      LEFT JOIN user_episode_state w ON w.user_id=$1 AND w.tmdb_series_id=er.tmdb_series_id
        AND w.season_number=er.season_number AND w.episode_number=er.episode_number
      LEFT JOIN ferrex.shared_ordinary_completions shared ON shared.owner_id=$1
        AND shared.canonical_media_key=ferrex.episode_watch_key(er.tmdb_series_id,s.local_watch_id,er.season_number,er.episode_number)
      LEFT JOIN ferrex.local_episode_progress lp ON $4::uuid IS NOT NULL AND lp.user_id=$1 AND lp.episode_id=er.id
      LEFT JOIN ferrex.profile_ranks($1) ranked ON ranked.id=er.id
     WHERE (($4::uuid IS NULL AND er.tmdb_series_id=$2 AND er.tmdb_series_id>0)
         OR (s.id=$4 AND (s.tmdb_id>0 OR s.local_watch_id>0)))
       AND s.library_id=ANY($3::uuid[]) AND f.library_id=s.library_id
       AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m
             WHERE m.file_id=f.id AND m.episode_id=er.id))
       AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
       AND er.tmdb_series_id IS NOT DISTINCT FROM s.tmdb_id AND er.season_number>=0 AND er.episode_number>=0
     ORDER BY er.season_number,er.episode_number,ranked.priority NULLS LAST,er.id
  ) chosen
 ORDER BY priority NULLS LAST,season_number,episode_number,id

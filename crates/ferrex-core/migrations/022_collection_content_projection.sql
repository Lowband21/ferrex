-- Identity-to-library projection only; callers must supply resolved grants.
CREATE VIEW content_media_libraries AS
    SELECT 'movie'::text AS kind,id,library_id FROM movie_references
    UNION ALL SELECT 'series'::text,id,library_id FROM series
    UNION ALL SELECT 'season'::text,se.id,s.library_id FROM season_references se JOIN series s ON s.id=se.series_id AND s.library_id=se.library_id
    UNION ALL SELECT 'episode'::text,e.id,s.library_id FROM episode_references e JOIN series s ON s.id=e.series_id;

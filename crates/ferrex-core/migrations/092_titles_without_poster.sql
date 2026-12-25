-- TMDB has no poster for some films and series, and they are titles all the same.
-- A server from before this cannot read them: it expects a poster everywhere.
ALTER TABLE ferrex.movie_metadata
    ALTER COLUMN primary_poster_image_id DROP NOT NULL;
ALTER TABLE ferrex.series_metadata
    ALTER COLUMN primary_poster_image_id DROP NOT NULL;

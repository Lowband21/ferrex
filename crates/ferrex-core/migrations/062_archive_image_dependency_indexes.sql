-- Image archive invalidation follows both primary artwork and cast profiles.
-- These lookups run inside the source writer's catalog epoch fence (060), so
-- scanning unrelated metadata/credits also delays prepared Browse/card reads.
-- Index each backlink, including both sides of the poster/backdrop OR lookups.
CREATE INDEX movie_metadata_primary_poster_image_id_idx ON movie_metadata(primary_poster_image_id);
CREATE INDEX movie_metadata_primary_backdrop_image_id_idx ON movie_metadata(primary_backdrop_image_id);
CREATE INDEX series_metadata_primary_poster_image_id_idx ON series_metadata(primary_poster_image_id);
CREATE INDEX series_metadata_primary_backdrop_image_id_idx ON series_metadata(primary_backdrop_image_id);
CREATE INDEX season_metadata_primary_poster_image_id_idx ON season_metadata(primary_poster_image_id);
CREATE INDEX episode_metadata_primary_thumbnail_image_id_idx ON episode_metadata(primary_thumbnail_image_id);
CREATE INDEX movie_cast_profile_image_id_idx ON movie_cast(profile_image_id);
CREATE INDEX series_cast_profile_image_id_idx ON series_cast(profile_image_id);
CREATE INDEX episode_cast_profile_image_id_idx ON episode_cast(profile_image_id);
CREATE INDEX episode_guest_stars_profile_image_id_idx ON episode_guest_stars(profile_image_id);

-- This is a scanner preference. Never change family, audience, media IDs
-- or play history when it is toggled or the experiment is switched off.
ALTER TABLE ferrex.libraries
    ADD COLUMN anime_profile boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT anime_profile_videos_only
        CHECK (NOT anime_profile OR library_type IN ('movies', 'tvshows'));

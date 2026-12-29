-- Each viewer decides independently whether unfinished episodes of a
-- particular series may reveal titles and stills. This is presentation
-- state, independent of the choice of playback order.
ALTER TABLE ferrex.catalog_viewers
    ADD COLUMN hide_episode_titles boolean NOT NULL DEFAULT false;
CREATE INDEX catalog_concealed_series
    ON ferrex.catalog_viewers(account_id,library_id,item_id)
    WHERE hide_episode_titles;

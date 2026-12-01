-- Keep physical file membership separate from the canonical episode and its
-- selected playback asset. The source records local numbering/order/placement.
CREATE TABLE ferrex.episode_file_memberships (
    file_id uuid NOT NULL REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    episode_id uuid NOT NULL REFERENCES ferrex.episode_references(id) ON DELETE CASCADE,
    position integer NOT NULL CHECK (position >= 0),
    source jsonb,
    PRIMARY KEY (file_id, episode_id)
);

CREATE INDEX episode_file_memberships_episode_idx
    ON ferrex.episode_file_memberships (episode_id);

INSERT INTO ferrex.episode_file_memberships (file_id, episode_id, position)
SELECT f.id, e.id, 0
FROM ferrex.episode_references e
JOIN ferrex.series s ON s.id = e.series_id
JOIN ferrex.media_files f ON f.id = e.file_id AND f.media_id = e.id
    AND f.media_type = 'episode' AND f.library_id = s.library_id;

CREATE TABLE ferrex.local_episode_keys (
    series_id uuid NOT NULL REFERENCES ferrex.series(id) ON DELETE CASCADE,
    local_key text NOT NULL,
    episode_id uuid NOT NULL UNIQUE REFERENCES ferrex.episode_references(id) ON DELETE CASCADE,
    PRIMARY KEY (series_id, local_key)
);

-- A local specials season and a catalog season can both lack poster art.
ALTER TABLE ferrex.season_metadata ALTER COLUMN primary_poster_image_id DROP NOT NULL;

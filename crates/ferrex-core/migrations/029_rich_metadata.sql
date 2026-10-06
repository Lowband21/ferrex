-- Fresh-schema support for complete provider metadata. No catalog backfill.
ALTER TABLE series_cast ADD COLUMN episode_count integer CHECK (episode_count >= 0);
ALTER TABLE series_crew ADD COLUMN episode_count integer CHECK (episode_count >= 0);
ALTER TABLE series_crew ADD COLUMN total_episode_count integer CHECK (total_episode_count >= 0);

-- Preserve the exact hydrated provider DTO, including optional endpoints and
-- per-role/job counts. Normalized child tables remain available for lookup.
CREATE TABLE media_metadata_snapshots (
    media_kind text NOT NULL CHECK (media_kind IN ('movie', 'series', 'episode')),
    media_id uuid NOT NULL,
    tmdb_id bigint NOT NULL CHECK (tmdb_id > 0),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    fetched_at timestamptz NOT NULL,
    PRIMARY KEY (media_kind, media_id)
);
CREATE INDEX media_metadata_snapshots_tmdb_idx ON media_metadata_snapshots(media_kind, tmdb_id);

-- Only successful complete responses are recorded. Absence is unknown, not
-- evidence of absence. Aggregate series credits never establish episode or
-- guest-star coverage. Freshness is scoped to each successfully fetched field.
CREATE TABLE media_metadata_coverage (
    media_kind text NOT NULL CHECK (media_kind IN ('movie', 'series', 'episode')),
    media_id uuid NOT NULL,
    field text NOT NULL,
    scope text NOT NULL CHECK (scope IN ('movie', 'series', 'series_aggregate', 'episode', 'episode_guest')),
    fetched_at timestamptz NOT NULL,
    PRIMARY KEY (media_kind, media_id, field, scope),
    FOREIGN KEY (media_kind, media_id) REFERENCES media_metadata_snapshots(media_kind, media_id) ON DELETE CASCADE
);

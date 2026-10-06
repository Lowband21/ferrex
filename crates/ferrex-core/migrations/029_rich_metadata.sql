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

-- Exact credit entries, including multiple provider credit IDs for the same
-- person/character/job. Legacy tables remain read-model compatibility indexes.
CREATE TABLE media_credit_entries (
    media_kind text NOT NULL,
    media_id uuid NOT NULL,
    credit_kind text NOT NULL CHECK (credit_kind IN ('cast','guest_stars','crew')),
    entry_index integer NOT NULL CHECK (entry_index >= 0),
    person_tmdb_id bigint NOT NULL,
    person_id uuid NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    credit_id text,
    character text,
    department text,
    job text,
    order_index integer,
    episode_count integer,
    total_episode_count integer,
    PRIMARY KEY (media_kind,media_id,credit_kind,entry_index),
    FOREIGN KEY (media_kind,media_id) REFERENCES media_metadata_snapshots(media_kind,media_id) ON DELETE CASCADE
);
CREATE INDEX media_credit_entries_person_idx ON media_credit_entries(person_tmdb_id,media_kind,credit_kind);

-- Reference deletion retires its provider snapshot and scoped evidence too.
CREATE FUNCTION delete_media_metadata_snapshot() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM media_metadata_snapshots WHERE media_kind=TG_ARGV[0] AND media_id=OLD.id;
    RETURN OLD;
END;
$$;
CREATE TRIGGER delete_movie_metadata_snapshot AFTER DELETE ON movie_references
    FOR EACH ROW EXECUTE FUNCTION delete_media_metadata_snapshot('movie');
CREATE TRIGGER delete_series_metadata_snapshot AFTER DELETE ON series
    FOR EACH ROW EXECUTE FUNCTION delete_media_metadata_snapshot('series');
CREATE TRIGGER delete_episode_metadata_snapshot AFTER DELETE ON episode_references
    FOR EACH ROW EXECUTE FUNCTION delete_media_metadata_snapshot('episode');

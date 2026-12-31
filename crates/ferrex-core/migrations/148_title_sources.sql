-- A title can have several files that play it, here and with others. This
-- keeps what a viewer picked, which file played in the place of the one that
-- an app asked for, and where somebody stopped in another cut.
SET LOCAL search_path = ferrex, public;

ALTER TABLE ferrex.playbacks ADD COLUMN plays_file_id uuid
    REFERENCES ferrex.media_files(id) ON DELETE CASCADE;
CREATE INDEX playbacks_plays_idx ON ferrex.playbacks (plays_file_id)
    WHERE plays_file_id IS NOT NULL;
COMMENT ON COLUMN ferrex.playbacks.plays_file_id IS
    'The file that plays, where it is not the one the app asked for';

CREATE TABLE ferrex.source_choices (
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    -- A film or an episode.
    media_uuid uuid NOT NULL,
    file_id uuid NOT NULL REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    chosen_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, media_uuid)
);
CREATE INDEX source_choices_by_file ON ferrex.source_choices (file_id);

-- `user_watch_progress` has the cut that somebody watched last. A position in
-- it means nothing in another one, so that has a row here meanwhile.
CREATE TABLE ferrex.cut_positions (
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    media_uuid uuid NOT NULL,
    -- How long the cut is, which tells it from the others.
    duration real NOT NULL CHECK (duration > 0),
    "position" real NOT NULL CHECK ("position" >= 0),
    last_watched bigint NOT NULL,
    PRIMARY KEY (user_id, media_uuid, duration)
);

-- The same limits as ferrex_sources::edition::Timeline::fit.
CREATE FUNCTION ferrex.is_same_cut(one real, other real)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT abs(one - other) <= 90
       AND abs(one - other) <= 0.015 * greatest(one, other)
$$;

CREATE FUNCTION ferrex.keep_cut_position() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- Finished, or forgotten because its viewer asked for it.
        DELETE FROM ferrex.cut_positions
        WHERE user_id = OLD.user_id AND media_uuid = OLD.media_uuid;
        RETURN NULL;
    END IF;
    INSERT INTO ferrex.cut_positions
        (user_id, media_uuid, duration, "position", last_watched)
    VALUES (OLD.user_id, OLD.media_uuid, OLD.duration, OLD."position",
            OLD.last_watched)
    ON CONFLICT (user_id, media_uuid, duration) DO UPDATE
    SET "position" = EXCLUDED."position",
        last_watched = EXCLUDED.last_watched;
    DELETE FROM ferrex.cut_positions
    WHERE user_id = NEW.user_id AND media_uuid = NEW.media_uuid
      AND ferrex.is_same_cut(duration, NEW.duration);
    RETURN NULL;
END
$$;
CREATE TRIGGER keep_cut_position
    AFTER UPDATE ON ferrex.user_watch_progress
    FOR EACH ROW
    WHEN (NOT ferrex.is_same_cut(OLD.duration, NEW.duration))
    EXECUTE FUNCTION ferrex.keep_cut_position();
CREATE TRIGGER forget_cut_positions
    AFTER DELETE ON ferrex.user_watch_progress
    FOR EACH ROW EXECUTE FUNCTION ferrex.keep_cut_position();

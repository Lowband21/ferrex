-- A library grant is independent of a person's history and ratings.
-- Scans, filename corrections and playlist edits never rewrite this data.
CREATE TABLE ferrex.catalog_viewers (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    edit_revision bigint NOT NULL DEFAULT 0 CHECK (edit_revision >= 0),
    watch_order text CHECK (watch_order IN ('story','broadcast','release','disc','chronological','absolute')),
    dialogue text CHECK (dialogue ~ '^[a-z]{2,3}/[a-z]{2,3}$'),
    favorite boolean NOT NULL DEFAULT false,
    rating smallint NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
    lyric_offset_ms integer NOT NULL DEFAULT 0 CHECK (abs(lyric_offset_ms::bigint) <= 30000),
    plays bigint NOT NULL DEFAULT 0 CHECK (plays >= 0),
    last_play timestamptz,
    position_ms bigint CHECK (position_ms >= 0),
    finished boolean NOT NULL DEFAULT false,
    PRIMARY KEY(account_id,library_id,item_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_viewer_recent ON ferrex.catalog_viewers(account_id,library_id,last_play DESC)
    WHERE last_play IS NOT NULL;
CREATE INDEX catalog_viewer_favorites ON ferrex.catalog_viewers(account_id,library_id,item_id)
    WHERE favorite;

-- A lease is a playback attempt. Keep its history independent of the
-- short-lived lease record. Retrying a checkpoint cannot count a second play.
CREATE TABLE ferrex.catalog_history (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    session_id uuid NOT NULL,
    first_play timestamptz NOT NULL DEFAULT now(),
    played_ms bigint NOT NULL DEFAULT 0 CHECK (played_ms >= 0),
    counted_at timestamptz,
    last_play timestamptz NOT NULL DEFAULT now(),
    finished boolean NOT NULL DEFAULT false,
    PRIMARY KEY(account_id,session_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_history_by_time ON ferrex.catalog_history(account_id,library_id,last_play DESC);

CREATE TABLE ferrex.catalog_viewer_heads (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    PRIMARY KEY(account_id,library_id)
);
CREATE FUNCTION ferrex.catalog_viewer_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO ferrex.catalog_viewer_heads AS h(account_id,library_id)
        VALUES (NEW.account_id,NEW.library_id)
        ON CONFLICT (account_id,library_id) DO UPDATE SET revision=h.revision+1;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_viewer_changed AFTER INSERT OR UPDATE ON ferrex.catalog_viewers
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_viewer_changed();

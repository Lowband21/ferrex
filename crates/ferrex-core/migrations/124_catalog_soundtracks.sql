-- An explicit credit names a recording key, never another user's file.
-- Resolve it at read time across only the viewer's enabled Music libraries.
CREATE TABLE ferrex.catalog_soundtracks (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    ordinal smallint NOT NULL CHECK (ordinal BETWEEN 0 AND 7),
    role text NOT NULL CHECK (role IN ('opening','ending','insert','theme')),
    recording text NOT NULL CHECK (length(recording)=64),
    release_track_id uuid,
    PRIMARY KEY(library_id,item_id,ordinal),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_media_notes(library_id,item_id) ON DELETE CASCADE
);

-- Records the authority to keep a particular revision temporarily.
-- No path, network credential, lease or device encryption key is saved.
CREATE TABLE ferrex.catalog_offline_permits (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    installation uuid NOT NULL,
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    edition_id uuid NOT NULL,
    rendition_id uuid NOT NULL,
    part_id uuid NOT NULL,
    manifest_revision bigint NOT NULL CHECK (manifest_revision > 0),
    asset_revision bigint NOT NULL CHECK (asset_revision > 0),
    audio_kbps smallint CHECK (audio_kbps IN (128,256)),
    issued_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL CHECK (expires_at > issued_at),
    FOREIGN KEY(library_id,item_id,edition_id)
        REFERENCES ferrex.catalog_editions(library_id,item_id,id) ON DELETE CASCADE,
    FOREIGN KEY(library_id,rendition_id)
        REFERENCES ferrex.catalog_renditions(library_id,id) ON DELETE CASCADE
);
CREATE INDEX catalog_offline_expiry ON ferrex.catalog_offline_permits(account_id,expires_at);

-- One immutable completion receipt per offline playback, including a
-- listen that left a newer server-side bookmark untouched.
ALTER TABLE ferrex.catalog_history
    ADD COLUMN offline_event jsonb,
    ADD COLUMN offline_revision bigint;

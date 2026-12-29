-- Ordinary video keeps its original catalogue, watch ledger and player tickets.
-- A transfer only references the selected item and a single whole file.
CREATE TABLE ferrex.profile_video_transfers (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    item_id uuid NOT NULL,
    file_id uuid NOT NULL REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    policy_revision bigint NOT NULL,
    corpus_revision bigint NOT NULL,
    manifest_revision bigint NOT NULL CHECK (manifest_revision > 0),
    asset_revision bigint NOT NULL CHECK (asset_revision > 0),
    root_path text NOT NULL,
    relative_path text NOT NULL,
    byte_len bigint NOT NULL CHECK (byte_len BETWEEN 1 AND 68719476736),
    modified_ns bigint NOT NULL,
    file_key text,
    media_type text NOT NULL CHECK (media_type LIKE 'video/%'),
    duration_ms bigint NOT NULL CHECK (duration_ms > 0),
    watch_key text NOT NULL,
    last_watch jsonb NOT NULL,
    device_revision bigint NOT NULL CHECK (device_revision >= 0),
    expires_at timestamptz NOT NULL DEFAULT (now()+interval '4 hours'),
    permit uuid UNIQUE,
    installation uuid,
    issued_at timestamptz,
    offline_until timestamptz,
    CHECK (num_nonnulls(permit,installation,issued_at,offline_until) IN (0,4)),
    CHECK (offline_until>issued_at)
);
CREATE INDEX profile_video_expiry ON ferrex.profile_video_transfers(account_id,expires_at);
CREATE INDEX profile_video_files ON ferrex.profile_video_transfers(file_id);
CREATE INDEX profile_video_libraries ON ferrex.profile_video_transfers(library_id);

-- A successful sync can be acknowledged again if the network fails just
-- after COMMIT. The receipt has no usable network or playback credential.
CREATE TABLE ferrex.profile_video_receipts (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    operation_id uuid NOT NULL,
    event jsonb NOT NULL,
    revision bigint,
    PRIMARY KEY (account_id,operation_id)
);

-- No personal video or mixed library can use this path. Shared episode
-- files have no single safe correspondence between a copy and a bookmark.
CREATE VIEW ferrex.profile_video_parts AS
SELECT p.library_id, p.item_id, p.part_id AS file_id, p.manifest_revision, p.asset_revision,
       f.file_path, f.file_size, f.fingerprint_mtime_ms, f.fingerprint_inode, l.paths, p.duration_ms
  FROM ferrex.catalog_manifest_parts p
  JOIN ferrex.libraries l ON l.id=p.library_id AND l.enabled AND l.anime_profile
   AND l.library_type IN ('movies','tvshows') AND l.private_owner_id IS NULL
  JOIN ferrex.media_files f ON f.id=p.asset_id AND f.library_id=l.id
 WHERE p.film_file AND p.available AND p.shared_ordinal IS NULL AND p.start_ms IS NULL AND p.end_ms IS NULL
   AND p.edition_id=p.item_id AND p.rendition_id=p.part_id AND p.part_id=p.asset_id
   -- The scanner publishes titles before background playback inspection.
   -- Only the authenticated transfer can measure a missing duration.
   AND p.position=0 AND (p.duration_ms IS NULL OR p.duration_ms>0) AND current_setting('ferrex.catalog_anime',true)='on';

CREATE VIEW ferrex.current_profile_transfers AS
SELECT t.* FROM ferrex.profile_video_transfers t
JOIN ferrex.profile_video_parts p ON p.library_id=t.library_id AND p.item_id=t.item_id AND p.file_id=t.file_id
 AND p.manifest_revision=t.manifest_revision AND p.asset_revision=t.asset_revision
 AND p.file_size=t.byte_len AND (p.duration_ms IS NULL OR p.duration_ms=t.duration_ms)
 AND t.root_path=ANY(p.paths)
 AND p.file_path = rtrim(t.root_path,'/') || '/' || t.relative_path;

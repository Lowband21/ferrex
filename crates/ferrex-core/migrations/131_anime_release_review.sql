-- Staging holds no catalog item, edition, part, order, search entry or
-- playback handle. Only the authorized review surface reads this view.
CREATE TABLE ferrex.catalog_anime_proposals (
    library_id uuid NOT NULL,
    asset_id uuid NOT NULL,
    item_id uuid NOT NULL DEFAULT gen_random_uuid(),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision>0),
    replacing boolean NOT NULL DEFAULT false,
    input_kind text NOT NULL,
    evidence jsonb NOT NULL CHECK (jsonb_typeof(evidence)='object'),
    artwork jsonb NOT NULL CHECK (jsonb_typeof(artwork)='array'),
    dependencies text[] NOT NULL,
    metadata_revision text NOT NULL CHECK (metadata_revision ~ '^[0-9a-f]{64}$'),
    stamp jsonb NOT NULL CHECK (jsonb_typeof(stamp)='array'),
    PRIMARY KEY(library_id,asset_id),
    UNIQUE(library_id,item_id),
    FOREIGN KEY(library_id,asset_id) REFERENCES ferrex.catalog_assets(library_id,id) ON DELETE CASCADE
);
CREATE INDEX pending_sidecars ON ferrex.catalog_anime_proposals USING gin(dependencies);
CREATE TABLE ferrex.catalog_proposed_pictures (
    library_id uuid NOT NULL, asset_id uuid NOT NULL, picture text NOT NULL,
    PRIMARY KEY(library_id,asset_id,picture),
    FOREIGN KEY(library_id,asset_id) REFERENCES ferrex.catalog_anime_proposals(library_id,asset_id) ON DELETE CASCADE,
    FOREIGN KEY(library_id,picture) REFERENCES ferrex.catalog_pictures(library_id,fingerprint) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX proposed_picture_references ON ferrex.catalog_proposed_pictures(library_id,picture);
CREATE OR REPLACE FUNCTION ferrex.catalog_release_picture() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_OP='UPDATE' AND OLD.picture IS NOT DISTINCT FROM NEW.picture THEN RETURN NULL; END IF;
    DELETE FROM ferrex.catalog_pictures
      WHERE library_id=OLD.library_id AND fingerprint=OLD.picture
        AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                         WHERE a.library_id=OLD.library_id AND a.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_proposed_pictures p
                         WHERE p.library_id=OLD.library_id AND p.picture=OLD.picture);
    RETURN NULL;
END $body$;
CREATE TRIGGER proposed_picture_unused AFTER DELETE ON ferrex.catalog_proposed_pictures
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_release_picture();

-- Keep a positive approval even when the reviewer chose the scanned title
-- unchanged. Legacy overlays still restore on an exact file stamp.
ALTER TABLE ferrex.catalog_review_sources ADD COLUMN approved_evidence text
    CHECK (approved_evidence ~ '^[0-9a-f]{64}$');
ALTER TABLE ferrex.catalog_deferred_matches
    ADD COLUMN approved_evidence text CHECK (approved_evidence ~ '^[0-9a-f]{64}$'),
    DROP CONSTRAINT catalog_deferred_matches_correction_check,
    ADD CONSTRAINT catalog_deferred_matches_correction_check CHECK (
        jsonb_typeof(correction)='object' AND (correction<>'{}'::jsonb OR approved_evidence IS NOT NULL)
    );
CREATE TRIGGER kept_approvals AFTER UPDATE OF approved_evidence ON ferrex.catalog_review_sources
    FOR EACH ROW WHEN (OLD.approved_evidence IS DISTINCT FROM NEW.approved_evidence)
    EXECUTE FUNCTION ferrex.kept_changed();

-- Both sides use the same correction and preview protocol. Keep it separate
-- from the public catalog so a new consumer cannot expose a proposal by default.
CREATE VIEW ferrex.catalog_review_queue AS
SELECT r.library_id,r.item_id,r.revision,coalesce(p.input_kind,r.input_kind) AS input_kind,
       coalesce(p.evidence,r.evidence) AS evidence,r.correction,r.previous,
       r.pending_audio,r.retain_audio,b.asset_id,i.title_pinned,i.title,
       EXISTS(SELECT FROM ferrex.catalog_artwork c WHERE c.library_id=r.library_id
              AND c.item_id=r.item_id AND c.slot='cover') AS has_cover,p.asset_id IS NOT NULL AS pending,
       CASE WHEN p.asset_id IS NOT NULL THEN r.evidence END AS published,
       CASE WHEN p.asset_id IS NOT NULL THEN r.input_kind END AS published_kind
  FROM ferrex.catalog_review_sources r
  JOIN ferrex.catalog_local_bindings b ON b.library_id=r.library_id AND b.item_id=r.item_id
  JOIN ferrex.catalog_items i ON i.library_id=r.library_id AND i.id=r.item_id
  LEFT JOIN ferrex.catalog_anime_proposals p ON p.library_id=b.library_id AND p.asset_id=b.asset_id
       AND p.item_id=r.item_id AND p.replacing
UNION ALL
SELECT p.library_id,p.item_id,p.revision,p.input_kind,p.evidence,'{}'::jsonb,NULL::jsonb,
       NULL::jsonb,false,p.asset_id,false,coalesce(p.evidence->>'title',''),
       EXISTS(SELECT FROM jsonb_array_elements(p.artwork) AS image
               WHERE image->>'slot'='cover' AND image->'selection' ? 'Selected'),true,NULL::jsonb,NULL::text
  FROM ferrex.catalog_anime_proposals p
  JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=p.asset_id AND a.available
 WHERE NOT p.replacing AND p.stamp=jsonb_build_array(a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key)
   AND NOT EXISTS (SELECT FROM ferrex.catalog_parts part
                    WHERE part.library_id=p.library_id AND part.asset_id=p.asset_id);

CREATE TRIGGER kept_release_deleted AFTER DELETE ON ferrex.catalog_review_sources
FOR EACH ROW WHEN (OLD.approved_evidence IS NOT NULL AND OLD.correction='{}'::jsonb)
EXECUTE FUNCTION ferrex.kept_changed();

CREATE OR REPLACE FUNCTION ferrex.kept_asset_changed() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF EXISTS (SELECT FROM ferrex.catalog_local_bindings b
               JOIN ferrex.catalog_review_sources r ON r.library_id=b.library_id AND r.item_id=b.item_id
              WHERE b.library_id=NEW.library_id AND b.asset_id=NEW.id
                AND (r.correction<>'{}'::jsonb OR r.approved_evidence IS NOT NULL))
    THEN NOTIFY ferrex_kept; END IF;
    RETURN NULL;
END $body$;

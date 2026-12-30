-- Attaching a catalog entry does not turn the local item into another
-- reference. The facts live with the exact approval in matches.json.
CREATE VIEW ferrex.profile_local_titles AS
SELECT v.id, v.library_id, d.media_id AS item_id, d.subject,
       (extract(epoch FROM v.decided_at)*1000000)::bigint AS stamp,
       v.before -> 'link' AS link
  FROM ferrex.match_verdicts v
  JOIN ferrex.match_decisions d ON d.library_id=v.library_id AND d.path=v.path
       AND d.id=v.id AND d.how='local' AND d.chosen IS NULL
       AND d.said=v.before #> '{decision,said}'
       AND d.media_id::text=d.said->>'local_item'
       AND d.subject=v.before #>> '{decision,subject}'
  JOIN ferrex.libraries l ON l.id=v.library_id AND l.enabled AND l.anime_profile
       AND l.private_owner_id IS NULL
 WHERE v.verdict='local' AND v.path=v.place AND d.said->>'local_episode_of' IS NULL
   AND current_setting('ferrex.catalog_anime',true)='on'
   AND ((d.subject='film' AND l.library_type='movies' AND EXISTS (
          SELECT FROM ferrex.movie_references r JOIN ferrex.media_files f
            ON f.library_id=r.library_id AND f.id=r.file_id AND f.media_id=r.id
          WHERE r.id=d.media_id AND r.library_id=d.library_id AND r.local_watch_id IS NOT NULL
            AND r.tmdb_id IS NULL AND f.is_available AND f.tombstoned_at IS NULL
            AND f.file_path=d.path))
     OR (d.subject='series' AND l.library_type='tvshows' AND EXISTS (
          SELECT FROM ferrex.series s WHERE s.id=d.media_id AND s.library_id=d.library_id
             AND s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL)));

-- Retain both the accepted local name and alternate names from the attachment.
CREATE VIEW ferrex.profile_link_names AS
SELECT p.library_id,p.item_id,p.subject,n.title
  FROM ferrex.profile_local_titles p CROSS JOIN LATERAL jsonb_array_elements_text(
       CASE WHEN jsonb_typeof(p.link->'names')='array' THEN p.link->'names' ELSE '[]'::jsonb END
  ) n(title) WHERE length(btrim(n.title)) BETWEEN 1 AND 512;

CREATE OR REPLACE VIEW ferrex.profile_film_aliases AS
SELECT m.library_id,m.id AS movie_id,alias.title
  FROM ferrex.profile_film_names n
  JOIN ferrex.media_files f ON f.id=n.file_id AND f.media_type='movie'
       AND f.is_available AND f.tombstoned_at IS NULL
  JOIN ferrex.movie_references m ON m.file_id=f.id AND m.library_id=f.library_id AND m.id=f.media_id
  JOIN ferrex.libraries l ON l.id=f.library_id AND l.enabled AND l.anime_profile
       AND l.library_type='movies' AND l.private_owner_id IS NULL
  CROSS JOIN LATERAL unnest(n.names) alias(title)
 WHERE current_setting('ferrex.catalog_anime',true)='on'
UNION
SELECT library_id,item_id,title FROM ferrex.profile_link_names WHERE subject='film';

CREATE OR REPLACE VIEW ferrex.profile_series_aliases AS
SELECT DISTINCT p.library_id,p.series_id,a.title
  FROM ferrex.profile_episodes p
  CROSS JOIN LATERAL jsonb_array_elements_text(
      CASE WHEN jsonb_typeof(p.evidence->'aliases')='array'
           THEN p.evidence->'aliases' ELSE '[]'::jsonb END
  ) a(title)
 WHERE length(btrim(a.title)) BETWEEN 1 AND 512
UNION
SELECT library_id,item_id,title FROM ferrex.profile_link_names WHERE subject='series';

-- Two normalized fallback images per verified catalog title. A new path
-- produces a new picture, leaving existing approval and undo keys intact.
CREATE TABLE ferrex.catalog_provider_images(
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    subject text NOT NULL CHECK(subject IN ('film','series')),
    tmdb bigint NOT NULL CHECK(tmdb BETWEEN 1 AND 2147483647),
    slot text NOT NULL CHECK(slot IN ('cover','backdrop')),
    path_key text NOT NULL CHECK(length(path_key)=64),
    picture text NOT NULL CHECK(picture ~ '^tmdb-jpeg-[0-9a-f]{64}$'),
    width integer NOT NULL CHECK(width BETWEEN 1 AND 4096),
    height integer NOT NULL CHECK(height BETWEEN 1 AND 4096),
    requested_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(library_id,subject,tmdb,slot,picture),
    FOREIGN KEY(library_id,picture) REFERENCES ferrex.catalog_pictures(library_id,fingerprint)
        DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX catalog_provider_by_picture ON ferrex.catalog_provider_images(library_id,picture);
CREATE INDEX catalog_provider_staged ON ferrex.catalog_provider_images(library_id,requested_at);
CREATE INDEX catalog_provider_approved ON ferrex.catalog_review_sources USING gin(correction jsonb_path_ops)
    WHERE correction ? 'catalog_details';

CREATE OR REPLACE FUNCTION ferrex.catalog_release_picture() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_OP='UPDATE' AND OLD.picture IS NOT DISTINCT FROM NEW.picture THEN RETURN NULL; END IF;
    DELETE FROM ferrex.catalog_pictures
      WHERE library_id=OLD.library_id AND fingerprint=OLD.picture
        AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a
                         WHERE a.library_id=OLD.library_id AND a.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_proposed_pictures p
                         WHERE p.library_id=OLD.library_id AND p.picture=OLD.picture)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_provider_images i
                         WHERE i.library_id=OLD.library_id AND i.picture=OLD.picture);
    RETURN NULL;
END $body$;
CREATE TRIGGER provider_picture_unused AFTER DELETE ON ferrex.catalog_provider_images
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_release_picture();

-- A stored correction selects only images returned for this library and
-- provider title. The public artwork endpoint never serves the staging area.
CREATE VIEW ferrex.catalog_description_images AS
 SELECT r.library_id,r.item_id,c.slot,c.picture,c.width,c.height
 FROM ferrex.catalog_review_sources r
 JOIN ferrex.catalog_provider_images c ON c.library_id=r.library_id AND
    ((c.subject='film' AND r.correction#>>'{catalog_match,source}'='tmdb_movie'
           AND c.tmdb::text=r.correction#>>'{catalog_match,id}')
     OR (c.subject='series' AND r.correction#>>'{catalog_match,source}'='tmdb_episode'
           AND c.tmdb::text=r.correction#>>'{catalog_match,series}'))
   AND c.picture=(r.correction->'catalog_details')->>c.slot;

-- Diagnostic only. A hold carries a short reason code, never the raw
-- response, credential, address or lookup term.
ALTER TABLE ferrex.catalog_anime_proposals ADD COLUMN lookup_issue jsonb
    CHECK (jsonb_typeof(lookup_issue)='string' AND octet_length(lookup_issue::text)<=48);

-- NULL preserves the legacy Review-only configuration. It never implies
-- permission to run provider searches during a scan.
ALTER TABLE ferrex.libraries ADD COLUMN anime_lookup text CHECK(
    anime_lookup IS NULL OR
    (library_type='mixed_video' AND anime_lookup IN
        ('local','review','review_artwork','automatic','automatic_artwork'))
);

-- Distinguish machine-verified, still-unedited matches from decisions
-- made in Review. NULL until a new release passes automatic comparison.
ALTER TABLE ferrex.catalog_review_sources ADD COLUMN verified_with_id boolean;
CREATE INDEX catalog_review_automatic ON ferrex.catalog_review_sources(library_id,item_id)
    WHERE verified_with_id IS NOT NULL;

-- Folder recovery preserves audit filters. An older record is deliberately
-- left unclassified. A TMDB id in an edit alone does not prove automation.
ALTER TABLE ferrex.catalog_deferred_matches ADD COLUMN verified_with_id boolean
    CHECK (verified_with_id IS NULL OR approved_evidence IS NOT NULL);

-- A failed probe or unusable sidecar has no safe proposed assignment.
-- Keep these files discoverable without creating a title or an approval ID.
CREATE INDEX catalog_scan_repairs ON ferrex.catalog_assets(library_id,id)
    WHERE issue IN ('probe_failed','invalid_metadata','family_mismatch','replacement_pending');
CREATE VIEW ferrex.catalog_anime_repairs AS
    SELECT a.library_id,a.id,a.relative_path,a.issue,a.missing_since
    FROM ferrex.catalog_assets a
    JOIN ferrex.libraries l ON l.id=a.library_id AND l.library_type='mixed_video'
    WHERE a.issue IN ('probe_failed','invalid_metadata','family_mismatch','replacement_pending');

-- A replacement proposal can outlive an unreadable file. Keep the evidence
-- to pick up after repair, while fencing every edit and lookup path.
ALTER VIEW ferrex.catalog_review_queue RENAME TO catalog_review_candidates;
CREATE VIEW ferrex.catalog_review_queue AS
    SELECT c.* FROM ferrex.catalog_review_candidates c
    WHERE (NOT c.pending OR EXISTS (
        SELECT FROM ferrex.catalog_assets a
        WHERE a.library_id=c.library_id AND a.id=c.asset_id AND a.available AND a.missing_since IS NULL))
    AND NOT EXISTS (SELECT FROM ferrex.catalog_anime_repairs r
        WHERE r.library_id=c.library_id AND r.id=c.asset_id);

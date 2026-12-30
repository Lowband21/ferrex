-- An arrival is an unavailable physical resource, with no binding or
-- edition. Wait for a complete listing before deciding if it is a copy,
-- a move, or a decision for a reviewer. No audio is stored here.
CREATE INDEX catalog_verified_audio ON ferrex.catalog_assets
  (library_id,(probe_notes->>'audio_digest'),seen_generation)
  WHERE content='audio' AND probe_version=2 AND probe_notes ? 'audio_digest';

CREATE TABLE ferrex.catalog_audio_arrivals (
  library_id uuid NOT NULL,
  asset_id uuid NOT NULL,
  candidate jsonb NOT NULL,
  evidence_key text,
  preview jsonb,
  decision jsonb,
  decision_generation bigint,
  CHECK ((decision IS NULL)=(decision_generation IS NULL)),
  revision bigint NOT NULL DEFAULT 1 CHECK (revision>0),
  PRIMARY KEY(library_id,asset_id),
  FOREIGN KEY(library_id,asset_id)
    REFERENCES ferrex.catalog_assets(library_id,id) ON DELETE CASCADE,
  CHECK ((evidence_key IS NULL) = (preview IS NULL)),
  CHECK (decision IS NULL OR preview IS NOT NULL)
);

CREATE VIEW ferrex.catalog_audio_move_requests AS
SELECT m.library_id,m.asset_id,m.revision,m.preview,m.decision
FROM ferrex.catalog_audio_arrivals m
JOIN ferrex.catalog_assets a ON a.library_id=m.library_id AND a.id=m.asset_id
WHERE m.preview IS NOT NULL AND a.issue='audio_arrival'
  AND NOT a.available AND a.missing_since IS NULL;

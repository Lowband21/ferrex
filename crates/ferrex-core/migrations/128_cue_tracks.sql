-- A CUE index identifies a time range on one verified disc image. The
-- source remains the only owner of the file and its review evidence.
CREATE TABLE ferrex.catalog_cue_tracks (
    library_id uuid NOT NULL,
    source_id uuid NOT NULL,
    item_id uuid NOT NULL,
    first_frame bigint NOT NULL CHECK(first_frame>=0),
    -- The last track ends at EOF, including any partial CD frame.
    after_frame bigint NOT NULL CHECK(after_frame=-1 OR after_frame>first_frame),
    sample_rate integer NOT NULL CHECK(sample_rate BETWEEN 1 AND 768000),
    duration_ms bigint NOT NULL CHECK(duration_ms>0),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY(library_id,source_id,first_frame,after_frame),
    UNIQUE(library_id,item_id),
    CHECK(source_id<>item_id),
    FOREIGN KEY(library_id,source_id) REFERENCES ferrex.catalog_items(library_id,id) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

CREATE OR REPLACE VIEW ferrex.catalog_inactive_ranges AS
    SELECT library_id,source_id AS item_id FROM ferrex.catalog_episode_slices WHERE active
    UNION ALL SELECT library_id,item_id FROM ferrex.catalog_episode_slices WHERE NOT active
    UNION ALL SELECT library_id,source_id FROM ferrex.catalog_cue_tracks WHERE active
    UNION ALL SELECT library_id,item_id FROM ferrex.catalog_cue_tracks WHERE NOT active;

-- A CUE item is delivered as a complete, independently seekable stream.
-- Its position and lyrics have a zero origin, independent of the parent.
CREATE OR REPLACE VIEW ferrex.catalog_manifest_parts AS
  SELECT p.library_id,p.item_id,p.edition_id,p.manifest_revision,p.rendition_id,
         p.preference,p.content,p.part_id,p.position,p.start_ms,p.end_ms,p.shared_ordinal,
         p.asset_id,p.asset_revision,coalesce(c.duration_ms,p.duration_ms) AS duration_ms,
         p.available,p.film_file
    FROM ferrex.catalog_all_parts p
    LEFT JOIN ferrex.catalog_cue_tracks c
      ON c.library_id=p.library_id AND c.item_id=p.item_id AND c.active
   WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                      WHERE s.library_id=p.library_id AND s.item_id=p.item_id);

-- Clients of the read-only music API should see the same tracks and
-- duration. Size is unknown until the lossless stream has been prepared.
CREATE OR REPLACE VIEW ferrex.catalog_music_audio AS
SELECT i.library_id, i.id, take.asset_id, take.duration_ms, CASE WHEN cue.item_id IS NULL THEN source.media_type ELSE 'audio/flac' END AS media_type,
       CASE WHEN cue.item_id IS NULL THEN source.byte_len END AS byte_len
  FROM ferrex.catalog_items i
  JOIN LATERAL (
    SELECT p.asset_id,p.duration_ms
      FROM ferrex.catalog_manifest_parts p
     WHERE p.library_id=i.library_id AND p.item_id=i.id AND p.content='audio' AND p.available
       AND NOT p.film_file AND p.position=0
       AND p.start_ms IS NULL AND p.end_ms IS NULL AND p.shared_ordinal IS NULL
       AND NOT EXISTS (SELECT FROM ferrex.catalog_manifest_parts extra
                        WHERE extra.library_id=p.library_id AND extra.item_id=p.item_id
                          AND extra.rendition_id=p.rendition_id AND extra.position>0)
     ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT 1
  ) take ON true
  JOIN ferrex.catalog_assets source ON source.library_id=i.library_id AND source.id=take.asset_id
  LEFT JOIN ferrex.catalog_cue_tracks cue ON cue.library_id=i.library_id AND cue.item_id=i.id AND cue.active
 WHERE i.family='music' AND i.kind='music.recording' AND source.media_type LIKE 'audio/%';

-- Prompt a one-time projection of CUE indexes imported by earlier
-- versions, while retaining cached stream probes and verified audio hashes.
UPDATE ferrex.catalog_local_bindings b SET metadata_key='cue-v2-pending'
 WHERE EXISTS (SELECT FROM ferrex.catalog_media_notes n
                WHERE n.library_id=b.library_id AND n.item_id=b.item_id
                  AND jsonb_typeof(n.notes#>'{music,cue_tracks}')='array'
                  AND n.notes#>'{music,cue_tracks,1}' IS NOT NULL);

-- An M3U refers to source files and can repeat them. Remember those
-- references separately from the currently playable intervals. A CUE
-- recut should not require another share walk or edit a user's own list.
ALTER TABLE ferrex.catalog_playlists ADD COLUMN imported_items uuid[];
UPDATE ferrex.catalog_playlists p SET imported_items=ARRAY(
    SELECT e.item_id FROM ferrex.catalog_playlist_entries e
    WHERE e.library_id=p.library_id AND e.playlist_id=p.id ORDER BY e.position
) WHERE owner_id IS NULL AND source_key IS NOT NULL;
CREATE INDEX catalog_playlist_imported ON ferrex.catalog_playlists USING gin(imported_items)
 WHERE owner_id IS NULL;

-- Older versions skipped verification on long recordings. Invalidate
-- only those cached probes. Existing proofs and all video stay intact.
UPDATE ferrex.catalog_assets a SET probe_version=1
  FROM ferrex.libraries l
 WHERE a.library_id=l.id AND l.library_type='music'
   AND a.content='audio' AND a.byte_len>268435456 AND a.probe_version=2
   AND a.probe_notes->>'audio_digest' IS NULL;

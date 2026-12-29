-- A projection of existing, playable audio for read-only music clients.
-- No credentials, filenames, listening facts, videos or second inventory.
CREATE VIEW ferrex.catalog_music_audio AS
SELECT i.library_id, i.id, take.asset_id, take.duration_ms, source.media_type, source.byte_len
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
 WHERE i.family='music' AND i.kind='music.recording' AND source.media_type LIKE 'audio/%';

CREATE INDEX catalog_music_parent ON ferrex.catalog_placements(library_id,child_id,scheme,parent_id)
    WHERE scheme IN ('album','songs','albums','music_videos');

-- A successful change retires the previous lease. Retain its identity
-- and accepted clock on the new lease so a lost reply can be retried.
ALTER TABLE ferrex.catalog_leases
    ADD COLUMN switched_from uuid,
    ADD COLUMN switch_ms bigint,
    ADD CONSTRAINT valid_linked_listen CHECK (
        (switched_from IS NULL AND switch_ms IS NULL) OR
        (switched_from IS NOT NULL AND switched_from <> id AND
         switch_ms IS NOT NULL AND switch_ms >= 0 AND continued_session IS NOT NULL)
    );

-- Browse, lyrics and playback use precisely the same clock test. A
-- shared display name or matching duration by itself never qualifies.
CREATE VIEW ferrex.catalog_recording_links AS
SELECT mine.library_id, mine.item_id, other.item_id AS related_id, entry.title,
       (other.notes#>>'{music,video}'='true') AS video,
       (other.notes#>>'{music,duration_ms}')::bigint AS duration_ms,
       coalesce(mine.verified_timeline AND other.verified_timeline AND
          (mine.notes#>>'{music,duration_ms}')::bigint > 0 AND
          (other.notes#>>'{music,duration_ms}')::bigint > 0 AND
          abs((mine.notes#>>'{music,duration_ms}')::bigint -
              (other.notes#>>'{music,duration_ms}')::bigint) <= 250, false) AS aligned
  FROM ferrex.catalog_media_notes mine
  JOIN ferrex.catalog_media_notes other ON other.library_id = mine.library_id
       AND other.link_key = mine.link_key AND other.item_id <> mine.item_id
  JOIN ferrex.catalog_entries entry ON entry.library_id = other.library_id
       AND entry.id = other.item_id AND entry.available
 WHERE mine.link_key IS NOT NULL AND mine.link_key <> ''
       AND mine.notes#>>'{music,video}' <> other.notes#>>'{music,video}';

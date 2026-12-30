-- A playlist's visibility never expands the audience of the library.
-- The same occurrence IDs serve a private list and its published order.
ALTER TABLE ferrex.catalog_playlists
    ADD COLUMN station uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private','shared','public')),
    ADD COLUMN shared_progress boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT playlist_private_place CHECK (visibility<>'private' OR NOT shared_progress),
    ADD COLUMN record_listens boolean NOT NULL DEFAULT true,
    ADD COLUMN music_assistant boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT playlist_bridge_audience CHECK (NOT music_assistant OR visibility='public'),
    ADD CONSTRAINT playlist_publisher CHECK (visibility='private' OR (owner_id IS NOT NULL AND source_key IS NULL));

CREATE TABLE ferrex.catalog_playlist_recipients (
    library_id uuid NOT NULL,
    playlist_id uuid NOT NULL,
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    PRIMARY KEY (library_id,playlist_id,user_id),
    FOREIGN KEY (library_id,playlist_id) REFERENCES ferrex.catalog_playlists(library_id,id) ON DELETE CASCADE
);
CREATE INDEX playlist_audience ON ferrex.catalog_playlist_recipients(user_id,library_id,playlist_id);
CREATE INDEX playlist_publications ON ferrex.catalog_playlists(library_id,id) WHERE visibility<>'private';

-- Callers check the viewer's current content scope and feature gates as
-- well. A disabled or out-of-scope publisher cannot expose an old order.
CREATE FUNCTION ferrex.readable_playlists(viewer uuid, shelf uuid)
RETURNS SETOF ferrex.catalog_playlists LANGUAGE sql STABLE AS $$
    SELECT p.* FROM ferrex.catalog_playlists p
    JOIN ferrex.libraries l ON l.id=p.library_id AND l.enabled
    WHERE p.library_id=shelf AND ferrex.content_account_can_read_library(viewer,shelf)
      AND (p.owner_id IS NULL OR p.owner_id=viewer OR (
        l.library_type='music' AND p.visibility<>'private'
        AND ferrex.content_account_can_read_library(p.owner_id,shelf)
        AND (p.visibility='public' OR EXISTS (
          SELECT FROM ferrex.catalog_playlist_recipients r
          WHERE r.library_id=shelf AND r.playlist_id=p.id AND r.user_id=viewer))))
$$;

-- The rule remains private even while its reviewed order is published.
CREATE FUNCTION ferrex.playlist_rule_matches(shelf uuid, listener uuid, mode text, term text,
    minimum_rating smallint, starred boolean, unplayed boolean, topic boolean)
RETURNS TABLE (item uuid, priority bigint, label text) LANGUAGE sql STABLE AS $$
             SELECT i.id,
                    CASE WHEN $3 IN ('recent','resume') THEN -(extract(epoch FROM v.last_play)*1000000)::bigint
                         WHEN $3='top' THEN -v.plays WHEN $3='rated' THEN -v.rating::bigint ELSE 0 END,
                    lower(i.title)
               FROM ferrex.catalog_items i
               LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
               LEFT JOIN ferrex.catalog_viewers v ON v.account_id=$2 AND v.library_id=i.library_id AND v.item_id=i.id
              WHERE i.library_id=$1 AND i.kind IN ('music.recording','film.movie','tv.episode')
                AND coalesce(v.rating,0)>=$5::smallint AND (NOT $6 OR v.favorite)
                AND (NOT $7 OR coalesce(v.plays,0)=0)
                AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                                 WHERE s.library_id=i.library_id AND s.item_id=i.id)
                AND CASE WHEN $8::boolean THEN i.id IN (
                    SELECT item_id FROM ferrex.catalog_playlist_topic($1,$3,$4::text))
                    ELSE $4='' OR i.id IN
                    (SELECT item_id FROM ferrex.catalog_local_matches(ARRAY[$1]::uuid[],$4)) END
                AND CASE $3
                  WHEN 'songs' THEN i.kind='music.recording' AND coalesce(n.notes#>>'{music,video}','false')='false'
                  WHEN 'videos' THEN i.kind='music.recording' AND n.notes#>>'{music,video}'='true'
                  WHEN 'episodes' THEN i.kind='tv.episode'
                  WHEN 'films' THEN i.kind='film.movie'
                  WHEN 'top' THEN v.plays>0
                  WHEN 'rated' THEN v.rating>0
                  WHEN 'favorites' THEN v.favorite
                  WHEN 'unplayed' THEN coalesce(v.plays,0)=0
                  WHEN 'recent' THEN v.last_play IS NOT NULL
                  WHEN 'resume' THEN v.last_play IS NOT NULL AND NOT v.finished AND v.position_ms>0
                  ELSE $8 OR $3='all' END
$$;

-- A term filters ordinary items. It cannot be opened, bookmarked or
-- counted as a new title. Update it in the same transaction as its tags.
CREATE TABLE ferrex.catalog_topics (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    axis text NOT NULL,
    label text NOT NULL,
    PRIMARY KEY (library_id,item_id,axis,label),
    FOREIGN KEY (library_id,item_id)
        REFERENCES ferrex.catalog_media_notes(library_id,item_id) ON DELETE CASCADE
);
CREATE INDEX catalog_topics_labels
    ON ferrex.catalog_topics(library_id,axis,lower(label),item_id);

CREATE FUNCTION ferrex.catalog_terms(k text, n jsonb)
RETURNS TABLE (axis text, label text)
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    WITH tags AS (SELECT n->'music' AS m,n->'anime' AS a),
    facts AS (
        SELECT attrs.* FROM tags CROSS JOIN LATERAL (VALUES
            ('genres',m->'genres'),('composers',m->'composers'),('conductors',m->'conductors'),
            ('performers',m->'performers'),('works',m->'work'),
            ('labels',m->'label'),('years',m->'year'),('codecs',m->'codec')
        ) AS attrs(key,val) WHERE k='music.recording'
        UNION ALL
        SELECT attrs.* FROM tags CROSS JOIN LATERAL (VALUES
            ('studios',a->'studios'),('cast',a->'cast'),('staff',a->'directors'),
            ('staff',a->'writers'),('languages',a->'languages'),
            ('subtitles',a->'subtitles'),('formats',a->'format'),
            ('genres',a->'genres'),('years',a->'year'),
            ('premieres',CASE WHEN a->>'released' ~ '^[0-9]{4}-(0[1-9]|1[012])-' THEN
                to_jsonb((ARRAY['Winter','Spring','Summer','Fall'])
                    [1+(substr(a->>'released',6,2)::int-1)/3] || ' ' || left(a->>'released',4)) END)
        ) AS attrs(key,val) WHERE k IN ('film.movie','tv.series')
    ), labels AS (
        SELECT key,btrim(value) AS name FROM facts,
            LATERAL jsonb_array_elements_text(CASE jsonb_typeof(val)
                WHEN 'array' THEN val WHEN 'number' THEN jsonb_build_array(val)
                WHEN 'string' THEN jsonb_build_array(val) ELSE '[]'::jsonb END)
    )
    SELECT key,min(name) FROM labels
     WHERE octet_length(name) BETWEEN 1 AND 256 AND name !~ '[[:cntrl:]]'
     GROUP BY key,lower(name)
$$;

CREATE FUNCTION ferrex.catalog_refresh_terms() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND NEW.notes IS NOT DISTINCT FROM OLD.notes THEN RETURN NEW; END IF;
    DELETE FROM ferrex.catalog_topics WHERE library_id=NEW.library_id AND item_id=NEW.item_id;
    INSERT INTO ferrex.catalog_topics(library_id,item_id,axis,label)
        SELECT i.library_id,i.id,t.axis,t.label FROM ferrex.catalog_items i,
               LATERAL ferrex.catalog_terms(i.kind,NEW.notes) t
         WHERE i.library_id=NEW.library_id AND i.id=NEW.item_id
           AND i.kind IN ('music.recording','film.movie','tv.series');
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_refresh_terms AFTER INSERT OR UPDATE OF notes ON ferrex.catalog_media_notes
    FOR EACH ROW EXECUTE FUNCTION ferrex.catalog_refresh_terms();

INSERT INTO ferrex.catalog_topics(library_id,item_id,axis,label)
    SELECT i.library_id,i.id,t.axis,t.label FROM ferrex.catalog_items i
      JOIN ferrex.catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
     CROSS JOIN LATERAL ferrex.catalog_terms(i.kind,n.notes) t
     WHERE i.kind IN ('music.recording','film.movie','tv.series');

CREATE VIEW ferrex.catalog_visible_topics AS
    SELECT t.* FROM ferrex.catalog_topics t
     WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                        WHERE s.library_id=t.library_id AND s.item_id=t.item_id)
       AND (NOT EXISTS (SELECT FROM ferrex.catalog_groups g
                         WHERE g.library_id=t.library_id AND g.item_id=t.item_id)
         OR EXISTS (SELECT FROM ferrex.catalog_placements p
                     WHERE p.library_id=t.library_id AND p.parent_id=t.item_id));

-- Smart playlists play songs from music tags and the main episode order
-- from matched series. Never expand a franchise into repeated occurrences.
-- For language choices check the actual episode as well as the whole series.
CREATE FUNCTION ferrex.catalog_playlist_topic(lib uuid,category text,term text)
RETURNS TABLE(item_id uuid)
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    WITH labels AS MATERIALIZED (
        SELECT t.item_id,t.label,lower(t.label)=lower(term) AS exact
          FROM ferrex.catalog_visible_topics t
         WHERE t.library_id=lib AND t.axis=category
           AND (term='' OR strpos(lower(t.label),lower(term))>0)
    ), selected AS (
        SELECT l.* FROM labels l WHERE l.exact OR NOT EXISTS (SELECT FROM labels WHERE exact)
    )
    SELECT s.item_id FROM selected s
      JOIN ferrex.catalog_items i ON i.library_id=lib AND i.id=s.item_id
      JOIN ferrex.catalog_media_notes m ON m.library_id=lib AND m.item_id=i.id
     WHERE i.kind='film.movie' OR i.kind='music.recording' AND coalesce(m.notes#>>'{music,video}','false')='false'
    UNION
    SELECT p.child_id FROM selected s
      JOIN ferrex.catalog_play_order p ON p.library_id=lib AND p.parent_id=s.item_id AND p.scheme='story'
      JOIN ferrex.catalog_items i ON i.library_id=lib AND i.id=p.child_id AND i.kind='tv.episode'
      JOIN ferrex.catalog_media_notes n ON n.library_id=lib AND n.item_id=p.child_id
     WHERE category NOT IN ('languages','subtitles') OR EXISTS (
        SELECT FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(n.notes->'anime'->category)='array'
                     THEN n.notes->'anime'->category ELSE '[]'::jsonb END)
         WHERE lower(value)=lower(s.label))
$$;

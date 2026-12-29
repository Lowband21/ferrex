-- Keep paging on a kind and the display key. Search title and tags
-- independently so an alias can use a posting list even when very few
-- titles match. No duplicate catalog and no access decisions in the index.
CREATE INDEX catalog_items_by_kind_title
    ON ferrex.catalog_items(library_id,kind,lower(title),id);
CREATE INDEX catalog_local_title_trgm ON ferrex.catalog_items
    USING gin(lower(title) public.gin_trgm_ops)
    WHERE family IN ('music','mixed_video');
CREATE INDEX catalog_local_notes_trgm ON ferrex.catalog_media_notes
    USING gin(lower(search_text) public.gin_trgm_ops);

-- A literal substring, including punctuation such as 100% and underscores.
CREATE FUNCTION ferrex.catalog_needle(term text) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT '%' || replace(replace(replace(lower(term),'!','!!'),'%','!%'),'_','!_') || '%'
$$;

CREATE FUNCTION ferrex.catalog_local_matches(libs uuid[],term text)
    RETURNS TABLE(library_id uuid,item_id uuid)
    LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT i.library_id,i.id FROM ferrex.catalog_items i
     WHERE term<>'' AND i.library_id=ANY(libs) AND i.family IN ('music','mixed_video')
       AND lower(i.title) LIKE ferrex.catalog_needle(term) ESCAPE '!'
    UNION
    SELECT n.library_id,n.item_id FROM ferrex.catalog_media_notes n
     WHERE term<>'' AND n.library_id=ANY(libs)
       AND (lower(n.search_text) LIKE ferrex.catalog_needle(term) ESCAPE '!'
            -- A text-search parser drops punctuation. Do not reinterpret
            -- a literal such as "100%_" as a query for the number 100.
            OR (term !~ '[^[:alnum:][:space:]]' AND
                to_tsvector('simple',n.search_text) @@ plainto_tsquery('simple',term)))
$$;

-- A normal album has dozens of tracks, often no videos at all. Consult
-- just the video keys while walking the recording index in display order.
CREATE INDEX catalog_video_recordings ON ferrex.catalog_media_notes(library_id,item_id)
    WHERE notes #>> '{music,video}'='true';

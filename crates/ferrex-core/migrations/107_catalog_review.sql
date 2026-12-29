-- Keep the latest successful scan separate from a person's corrections.
-- Raw grouping evidence can include a local path. It is never sent to players.
CREATE TABLE ferrex.catalog_review_sources (
    library_id uuid NOT NULL,
    item_id uuid NOT NULL,
    input_kind text NOT NULL,
    evidence jsonb NOT NULL CHECK (jsonb_typeof(evidence)='object'),
    correction jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(correction)='object'),
    previous jsonb,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    preferred_at timestamptz,
    PRIMARY KEY(library_id,item_id),
    FOREIGN KEY(library_id,item_id) REFERENCES ferrex.catalog_items(library_id,id) ON DELETE CASCADE
);

-- In a mixed library only, a movie/episode classification is reversible.
-- A manual non-story relationship must be resolved before reclassification.
CREATE OR REPLACE FUNCTION ferrex.catalog_item_edited() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(OLD.library_id,OLD.id,OLD.family) IS DISTINCT FROM ROW(NEW.library_id,NEW.id,NEW.family)
       OR (OLD.kind<>NEW.kind AND NOT (
           NEW.family='mixed_video' AND OLD.kind IN ('film.movie','tv.episode')
           AND NEW.kind IN ('film.movie','tv.episode') AND NOT EXISTS (
              SELECT FROM ferrex.catalog_placements p
               WHERE p.library_id=OLD.library_id AND p.child_id=OLD.id
                 AND p.local_sort IS NULL AND p.scheme<>'story'))) THEN
        RAISE EXCEPTION 'immutable catalog identity' USING ERRCODE='23514';
    END IF;
    NEW.revision := OLD.revision+1;
    RETURN NEW;
END $$;

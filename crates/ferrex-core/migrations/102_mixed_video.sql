-- Preserve the immutable family and audience of every existing library.
ALTER TABLE ferrex.libraries
    DROP CONSTRAINT libraries_library_type_check,
    ADD CONSTRAINT libraries_library_type_check CHECK (library_type IN (
        'movies', 'tvshows', 'personal_videos', 'creator_videos', 'music',
        'audiobooks', 'podcasts', 'books', 'comics', 'photos', 'mixed_video'
    ));

-- catalog_items references the existing UNIQUE (kind,family) constraint.
-- One video kind may now occur in more than one family.
ALTER TABLE ferrex.catalog_kinds DROP CONSTRAINT catalog_kinds_pkey;
INSERT INTO ferrex.catalog_kinds(kind, family) VALUES
    ('film.movie','mixed_video'), ('tv.series','mixed_video'),
    ('tv.season','mixed_video'), ('tv.episode','mixed_video');

CREATE OR REPLACE VIEW ferrex.catalog_directory AS
SELECT l.id AS library_id, l.library_type, l.name, l.enabled,
       coalesce(p.revision,0) + CASE WHEN l.library_type IN ('movies','tvshows','mixed_video')
           THEN s.sequence ELSE 0 END AS revision
  FROM ferrex.libraries l CROSS JOIN ferrex.catalog_index_state s
  LEFT JOIN ferrex.catalog_publications p ON p.library_id=l.id;

-- One bounded history for complete, cancelled and failed user/scheduled walks.
-- Incremental filesystem notifications do not push manual walks out of view.
CREATE TABLE ferrex.catalog_walks (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    library_id uuid NOT NULL REFERENCES ferrex.libraries(id) ON DELETE CASCADE,
    asked boolean NOT NULL,
    began timestamptz NOT NULL,
    finished timestamptz NOT NULL DEFAULT now(),
    result text NOT NULL CHECK (result IN ('completed','failed','canceled')),
    folders bigint NOT NULL CHECK (folders >= 0),
    inspected bigint NOT NULL CHECK (inspected >= 0),
    problems bigint NOT NULL CHECK (problems >= 0)
);
CREATE INDEX catalog_walks_recent ON ferrex.catalog_walks(library_id, finished DESC, id);

-- A full metadata refresh must keep editions, manual corrections and positions.
ALTER TABLE ferrex.catalog_assets ADD COLUMN probe_version integer NOT NULL DEFAULT 0;

-- The ordinary Series projection keeps its existing membership, stream and
-- watch keys. A chosen order changes the traversal for just this account.
CREATE TABLE ferrex.profile_series_orders (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    series_id uuid NOT NULL REFERENCES ferrex.series(id) ON DELETE CASCADE,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    dialogue text CHECK (dialogue ~ '^[a-z]{2,3}/[a-z]{2,3}$'),
    scheme text CHECK (scheme IN ('story','broadcast','disc','absolute','release','chronological')),
    PRIMARY KEY (account_id,series_id)
);

CREATE VIEW ferrex.profile_episodes AS
SELECT s.library_id,e.series_id,e.id,e.season_number,e.episode_number,
       m.source #> '{sidecar,anime}' AS evidence
  FROM ferrex.series s
  JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled AND l.anime_profile
       AND l.library_type='tvshows' AND l.private_owner_id IS NULL
  JOIN ferrex.episode_references e ON e.series_id=s.id AND e.tmdb_series_id=s.tmdb_id
  JOIN ferrex.media_files f ON f.id=e.file_id AND f.library_id=s.library_id
       AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
  LEFT JOIN ferrex.episode_file_memberships m ON m.file_id=f.id AND m.episode_id=e.id
 WHERE current_setting('ferrex.catalog_anime',true)='on'
   AND (f.media_id=e.id OR m.episode_id IS NOT NULL);

-- Names are read through the same available file memberships as orders.
-- DISTINCT avoids repeating a show alias for every release in the series.
CREATE VIEW ferrex.profile_series_aliases AS
SELECT DISTINCT p.library_id,p.series_id,a.title
  FROM ferrex.profile_episodes p
  CROSS JOIN LATERAL jsonb_array_elements_text(
      CASE WHEN jsonb_typeof(p.evidence->'aliases')='array'
           THEN p.evidence->'aliases' ELSE '[]'::jsonb END
  ) a(title)
 WHERE length(btrim(a.title)) BETWEEN 1 AND 512;

-- A confirmed film keeps its provider metadata and any manual correction.
-- Local names disappear when that file is no longer the selected release.
CREATE TABLE ferrex.profile_film_names (
    file_id uuid PRIMARY KEY REFERENCES ferrex.media_files(id) ON DELETE CASCADE,
    names text[] NOT NULL CHECK(cardinality(names) BETWEEN 1 AND 32)
);

CREATE VIEW ferrex.profile_film_aliases AS
SELECT m.library_id,m.id AS movie_id,alias.title
  FROM ferrex.profile_film_names n
  JOIN ferrex.media_files f ON f.id=n.file_id AND f.media_type='movie'
       AND f.is_available AND f.tombstoned_at IS NULL
  JOIN ferrex.movie_references m ON m.file_id=f.id AND m.library_id=f.library_id AND m.id=f.media_id
  JOIN ferrex.libraries l ON l.id=f.library_id AND l.enabled AND l.anime_profile
       AND l.library_type='movies' AND l.private_owner_id IS NULL
  CROSS JOIN LATERAL unnest(n.names) alias(title)
 WHERE current_setting('ferrex.catalog_anime',true)='on';

-- A label such as 12.5 may sort, but never changes the provider coordinate.
CREATE FUNCTION ferrex.profile_rank(tags jsonb, scheme text) RETURNS numeric
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE WHEN key ~ '^[0-9]{1,10}([.][0-9]{1,3})?$' THEN key::numeric END
      FROM (SELECT CASE scheme
               WHEN 'story' THEN tags->>'order'
               WHEN 'disc' THEN tags->>'disc_order'
               WHEN 'release' THEN replace(tags->>'released','-','')
               WHEN 'chronological' THEN tags->>'chronological'
               WHEN 'absolute' THEN split_part(tags->>'absolute','-',1)
               WHEN 'broadcast' THEN tags->>'broadcast'
            END AS key) k
$$;

-- Avoid expanding every possible ordering when Home only needs the user's
-- current choice. Append regular episodes with missing evidence in aired order.
CREATE FUNCTION ferrex.profile_ranks(viewer uuid)
    RETURNS TABLE(id uuid, priority numeric, included boolean)
    LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT e.id,k.priority,k.priority IS NOT NULL OR
           (e.season_number>0 AND (e.evidence->>'optional') IS DISTINCT FROM 'true')
      FROM ferrex.profile_episodes e
      LEFT JOIN ferrex.profile_series_orders v ON v.series_id=e.series_id AND v.account_id=viewer
      CROSS JOIN LATERAL (SELECT ferrex.profile_rank(e.evidence,coalesce(v.scheme,'story')) AS priority) k
$$;

CREATE VIEW ferrex.profile_placements AS
SELECT library_id,id,series_id AS parent_id,id AS child_id,NULL::uuid AS edition_id,scheme,
       (row_number() OVER (PARTITION BY library_id,series_id,scheme
                          ORDER BY priority NULLS LAST,season_number,episode_number,id)-1)::integer AS position
  FROM (
    SELECT e.*,k.scheme,r.priority,
           bool_or(r.priority IS NOT NULL) OVER (PARTITION BY e.library_id,e.series_id,k.scheme) AS supplied
      FROM ferrex.profile_episodes e
      CROSS JOIN (VALUES ('story'),('broadcast'),('disc'),('absolute'),('release'),('chronological'),('extras')) k(scheme)
      CROSS JOIN LATERAL (SELECT ferrex.profile_rank(e.evidence,k.scheme) AS priority) r
  ) p
 WHERE priority IS NOT NULL OR
       CASE WHEN scheme='extras' THEN season_number=0 OR evidence->>'optional'='true'
            ELSE (supplied OR scheme IN ('story','broadcast')) AND season_number>0
                 AND (evidence->>'optional') IS DISTINCT FROM 'true' END;

ALTER VIEW ferrex.catalog_orderings RENAME TO catalog_base_orderings;
CREATE VIEW ferrex.catalog_orderings AS
SELECT * FROM ferrex.catalog_base_orderings
UNION ALL
SELECT * FROM ferrex.profile_placements;

CREATE OR REPLACE VIEW ferrex.catalog_play_order AS
SELECT * FROM ferrex.catalog_base_orderings o
 WHERE NOT ferrex.catalog_superseded(o.library_id,o.id,o.child_id)
UNION ALL
SELECT * FROM ferrex.profile_placements;

-- A cursor obtained before enabling or disabling a profile cannot be
-- continued against a different set of children.
CREATE FUNCTION ferrex.profile_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO ferrex.catalog_publications AS p(library_id,revision)
    VALUES (NEW.id,1)
    ON CONFLICT(library_id) DO UPDATE SET revision=p.revision+1;
    RETURN NEW;
END $$;
CREATE TRIGGER profile_changed AFTER UPDATE OF anime_profile ON ferrex.libraries
    FOR EACH ROW WHEN (OLD.anime_profile IS DISTINCT FROM NEW.anime_profile)
    EXECUTE FUNCTION ferrex.profile_changed();

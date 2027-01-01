-- What administrators see of a catalogue: a poster, where each title stands and
-- why, and what helps them to say which title something is.
SET LOCAL search_path = ferrex, public;

ALTER TABLE ferrex.origin_offers
    -- Where the origin says that the poster is. Only this server goes there.
    ADD COLUMN cover text CHECK (octet_length(cover) <= 2000),
    -- Why nobody can be sure which title it is, and what the origin says when
    -- it is asked about it alone. It goes when the origin means another one.
    ADD COLUMN evidence jsonb CHECK (jsonb_typeof(evidence) = 'object');
CREATE INDEX origin_offers_by_age ON ferrex.origin_offers
    (origin_id, kind, (coalesce(changed_at, first_seen)), id)
    WHERE withdrawn_at IS NULL;
CREATE INDEX origin_offers_unclear ON ferrex.origin_offers (origin_id)
    WHERE matched IN ('doubtful', 'none') AND withdrawn_at IS NULL;

-- Who had the file that somebody watched. A picked source and one that stands
-- in play in the place of the file that an app asks for.
ALTER TABLE ferrex.playback_history
    ADD COLUMN origin_id uuid REFERENCES ferrex.origins(id) ON DELETE SET NULL;
UPDATE ferrex.playback_history watched SET origin_id = file.origin_id
FROM ferrex.media_files file
WHERE file.id = watched.media_file_id AND file.origin_id IS NOT NULL;
CREATE INDEX playback_history_from_origin
    ON ferrex.playback_history (origin_id, ended_at)
    WHERE origin_id IS NOT NULL;

-- How far a title gets with a rule before something keeps it out: 0 it is in
-- another section, 1 it is for adults only, 2 it is in another language, 3 its
-- picture is too small, 4 the origin does not tell its language, 5 nor its
-- picture. 6 is what origin_rule_takes says as well.
CREATE FUNCTION ferrex.origin_rule_stage(
    rule ferrex.origin_rules, offer ferrex.origin_offers
) RETURNS integer LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE
        WHEN NOT coalesce(rule.sections && offer.sections, true) THEN 0
        WHEN offer.adult AND NOT rule.adult THEN 1
        WHEN NOT coalesce(offer.language = ANY(rule.languages), true) THEN 2
        WHEN offer.height < rule.min_height THEN 3
        WHEN rule.unsure THEN 6
        WHEN rule.languages IS NOT NULL AND offer.language IS NULL THEN 4
        WHEN rule.min_height IS NOT NULL AND offer.height IS NULL THEN 5
        ELSE 6 END
$$;

-- Where every film and series of an origin stands with these rules, which are
-- rows of origin_rules in the order of their created_at, that one being the
-- number of the rule in seconds. So nobody has to save rules to see what they
-- would do. `stage` is the furthest that a title gets with any of them, or
-- nothing without a rule for its kind. `library` has a file of it now.
CREATE FUNCTION ferrex.origin_standing(origin uuid, rules jsonb)
RETURNS TABLE (
    offer ferrex.origin_offers, stage integer, rule integer, wanted boolean,
    unclear boolean, library uuid
) LANGUAGE sql STABLE PARALLEL SAFE ROWS 10000 AS $$
    SELECT listed, best.stage, best.rule,
           best.stage IS NOT NULL
           AND coalesce(listed.verdict = 'take', best.stage = 6),
           best.stage IS NOT NULL
           AND coalesce(listed.verdict = 'take', best.stage = 6)
           AND listed.matched IN ('doubtful', 'none'),
           CASE listed.kind WHEN 'film' THEN (
               SELECT file.library_id FROM ferrex.media_files file
               WHERE file.offer_id = listed.id AND file.is_available
           ) ELSE (
               SELECT file.library_id FROM ferrex.origin_offers part
               JOIN ferrex.media_files file
                 ON file.offer_id = part.id AND file.is_available
               WHERE part.series_id = listed.id
               LIMIT 1
           ) END
    FROM ferrex.origin_offers listed
    CROSS JOIN LATERAL (
        SELECT max(ferrex.origin_rule_stage(one, listed)) AS stage,
               extract(epoch FROM min(one.created_at) FILTER (
                   WHERE ferrex.origin_rule_stage(one, listed) = 6
               ))::integer AS rule
        FROM jsonb_populate_recordset(
            NULL::ferrex.origin_rules, origin_standing.rules) AS one
        WHERE one.holds = CASE listed.kind WHEN 'film' THEN 'films'
                                           ELSE 'series' END
    ) best
    WHERE listed.origin_id = origin_standing.origin
      AND listed.kind <> 'episode' AND listed.withdrawn_at IS NULL
$$;

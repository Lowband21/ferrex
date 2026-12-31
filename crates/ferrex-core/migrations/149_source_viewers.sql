-- An administrator can keep a source to some accounts. Who sees a title still
-- depends on its library alone. This decides who may play it from there.
SET LOCAL search_path = ferrex, public;

ALTER TABLE ferrex.origins
    ADD COLUMN for_everybody boolean NOT NULL DEFAULT true;

CREATE TABLE ferrex.origin_viewers (
    origin_id uuid NOT NULL REFERENCES ferrex.origins(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    PRIMARY KEY (origin_id, user_id)
);
CREATE INDEX origin_viewers_by_user ON ferrex.origin_viewers (user_id);

CREATE FUNCTION ferrex.may_watch_from(viewer uuid, source uuid)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM ferrex.origins origin
        WHERE origin.id = source AND (origin.for_everybody OR EXISTS (
            SELECT FROM ferrex.origin_viewers one
            WHERE one.origin_id = origin.id AND one.user_id = viewer)))
$$;

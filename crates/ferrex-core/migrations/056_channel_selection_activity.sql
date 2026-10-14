-- Sole channel-domain selector/history extension. Prior051-055 stay immutable.
DO $$
DECLARE app_schema text;
BEGIN
    SELECT n.nspname INTO app_schema FROM pg_class c
    JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE c.relname='channels' AND c.relkind IN ('r','p')
      AND n.nspname IN ('ferrex','public')
    ORDER BY CASE WHEN n.nspname='ferrex' THEN 0 ELSE 1 END LIMIT 1;
    IF app_schema IS NULL THEN RAISE EXCEPTION 'channel schema unavailable'; END IF;
    PERFORM set_config('search_path',format('%I, public',app_schema),false);
END $$;

CREATE TABLE channel_independent_selections (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL,
    canonical_series_key text NOT NULL CHECK(canonical_series_key ~ '^v1:tmdb:series:[1-9][0-9]*$'),
    revision bigint NOT NULL CHECK(revision>0),
    selection jsonb NOT NULL CHECK(jsonb_typeof(selection)='object' AND selection->>'kind' IN ('all','only')),
    definition_revision bigint NOT NULL CHECK(definition_revision>0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,channel_id,canonical_series_key),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id)
);

CREATE TABLE channel_activity_facts (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL,
    event_id uuid NOT NULL,
    event_order bigint GENERATED ALWAYS AS IDENTITY,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    kind text NOT NULL CHECK(kind IN ('played','skipped')),
    channel_kind text NOT NULL CHECK(channel_kind IN ('finite','personal')),
    session_id uuid NOT NULL,
    lineup_id uuid,
    occurrence_id uuid NOT NULL,
    viewing_id uuid,
    turn_id uuid,
    source_id uuid,
    canonical_media_key text,
    media_id jsonb NOT NULL,
    channel_command_id uuid,
    watch_command_id uuid,
    PRIMARY KEY(owner_id,event_id),
    UNIQUE(event_order),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id),
    FOREIGN KEY(owner_id,viewing_id) REFERENCES watch_viewings(owner_id,viewing_id),
    FOREIGN KEY(owner_id,turn_id) REFERENCES channel_turns(owner_id,turn_id),
    FOREIGN KEY(owner_id,channel_command_id) REFERENCES channel_receipts(owner_id,command_id),
    FOREIGN KEY(owner_id,watch_command_id) REFERENCES watch_command_receipts(owner_id,command_id),
    CHECK(channel_command_id IS NOT NULL OR watch_command_id IS NOT NULL),
    CHECK(kind<>'skipped' OR channel_command_id IS NOT NULL),
    CHECK((channel_kind='finite' AND lineup_id IS NOT NULL AND turn_id IS NULL AND source_id IS NULL)
       OR (channel_kind='personal' AND lineup_id IS NULL AND turn_id IS NOT NULL AND source_id IS NOT NULL))
);
CREATE INDEX channel_activity_recent ON channel_activity_facts(owner_id,channel_id,event_order DESC);
CREATE UNIQUE INDEX channel_activity_one_played_viewing ON channel_activity_facts(owner_id,viewing_id)
    WHERE kind='played' AND viewing_id IS NOT NULL;
CREATE UNIQUE INDEX channel_activity_one_played_finite_occurrence ON channel_activity_facts(owner_id,channel_id,session_id,lineup_id,occurrence_id)
    WHERE kind='played' AND viewing_id IS NULL;
CREATE UNIQUE INDEX channel_activity_one_skip_command ON channel_activity_facts(owner_id,channel_command_id)
    WHERE kind='skipped';

CREATE FUNCTION channel_activity_fact_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' OR EXISTS(SELECT 1 FROM users WHERE id=OLD.owner_id) THEN
        RAISE EXCEPTION 'channel activity fact is retained';
    END IF;
    RETURN OLD;
END $$;
CREATE TRIGGER channel_activity_fact_immutable BEFORE UPDATE OR DELETE ON channel_activity_facts
    FOR EACH ROW EXECUTE FUNCTION channel_activity_fact_immutable();

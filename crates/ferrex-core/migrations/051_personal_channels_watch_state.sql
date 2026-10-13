-- Additive personal scheduler and watch ledger. Existing ordinary projections
-- are untouched. Legacy baseline setup is a separate deliberate local action.
DO $$
DECLARE app_schema text;
BEGIN
    SELECT n.nspname INTO app_schema FROM pg_class c
    JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE c.relname='libraries' AND c.relkind IN ('r','p')
      AND n.nspname IN ('ferrex','public')
    ORDER BY CASE WHEN n.nspname='ferrex' THEN 0 ELSE 1 END LIMIT 1;
    IF app_schema IS NULL THEN RAISE EXCEPTION 'application schema unavailable'; END IF;
    PERFORM set_config('search_path',format('%I, public',app_schema),false);
END $$;

-- Existing accounts retain legacy projection semantics until the explicit
-- bounded local seed commits. Future empty accounts need no historical setup.
ALTER TABLE catalog_index_watch_sequence ADD COLUMN global_watch_ready boolean NOT NULL DEFAULT false;
ALTER TABLE catalog_index_watch_sequence ALTER COLUMN global_watch_ready SET DEFAULT true;

ALTER TABLE channels ADD CONSTRAINT channels_owner_id_unique UNIQUE(owner_id,id);
ALTER TABLE channels ADD COLUMN personal_follow_role text
    CHECK(personal_follow_role IS NULL OR personal_follow_role='normal_personal');
ALTER TABLE channels ADD COLUMN personal_archived boolean NOT NULL DEFAULT false;
CREATE UNIQUE INDEX channel_normal_personal_role ON channels(owner_id,personal_follow_role)
    WHERE personal_follow_role='normal_personal' AND NOT personal_archived;

CREATE TABLE channel_shared_cursors (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    cursor_id uuid NOT NULL,
    channel_id uuid NOT NULL,
    canonical_key text NOT NULL CHECK(canonical_key ~ '^v1:tmdb:(series|movie):[1-9][0-9]*$'),
    cycle bigint NOT NULL DEFAULT 0 CHECK(cycle>=0),
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    initialized_from text NOT NULL CHECK(initialized_from IN ('from_ordinary','beginning')),
    initialization_provenance jsonb NOT NULL,
    PRIMARY KEY(owner_id,cursor_id),
    UNIQUE(owner_id,channel_id,canonical_key),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id)
);
CREATE TABLE channel_source_states (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL,
    source_id uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    traversal jsonb NOT NULL,
    suspended_turn_id uuid,
    PRIMARY KEY(owner_id,channel_id,source_id),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id)
);
CREATE TABLE channel_turns (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    turn_id uuid NOT NULL,
    channel_id uuid NOT NULL,
    source_id uuid NOT NULL,
    source_revision bigint NOT NULL CHECK(source_revision>=0),
    document jsonb NOT NULL,
    content_hash text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,turn_id),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id)
);
ALTER TABLE channel_source_states ADD FOREIGN KEY(owner_id,suspended_turn_id)
    REFERENCES channel_turns(owner_id,turn_id);

CREATE TABLE watch_viewings (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    viewing_id uuid NOT NULL,
    canonical_media_key text NOT NULL CHECK(canonical_media_key ~ '^v1:tmdb:(movie:[1-9][0-9]*|episode:[1-9][0-9]*:[0-9]+:[0-9]+)$'),
    media_id jsonb NOT NULL,
    progress_policy text NOT NULL CHECK(progress_policy IN ('ordinary','independent')),
    channel_id uuid,
    cursor_id uuid,
    cursor_cycle bigint CHECK(cursor_cycle>=0),
    finite_session_id uuid,
    finite_lineup_id uuid,
    finite_occurrence_id uuid,
    device_id uuid,
    delivery_id uuid,
    delivery_revision bigint NOT NULL DEFAULT 0 CHECK(delivery_revision>=0),
    server_generation bigint NOT NULL DEFAULT 0 CHECK(server_generation>=0),
    local_engine_generation bigint CHECK(local_engine_generation>=0),
    event_sequence bigint CHECK(event_sequence>=0),
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    position_ms bigint NOT NULL DEFAULT 0 CHECK(position_ms>=0),
    duration_ms bigint CHECK(duration_ms>0),
    completion_recorded boolean NOT NULL DEFAULT false,
    playback_closed boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,viewing_id),
    FOREIGN KEY(owner_id,channel_id) REFERENCES channels(owner_id,id),
    FOREIGN KEY(owner_id,cursor_id) REFERENCES channel_shared_cursors(owner_id,cursor_id),
    CHECK((progress_policy='independent' AND channel_id IS NOT NULL AND cursor_id IS NOT NULL AND cursor_cycle IS NOT NULL)
        OR (progress_policy='ordinary' AND cursor_id IS NULL AND cursor_cycle IS NULL)),
    CHECK((finite_session_id IS NULL AND finite_lineup_id IS NULL AND finite_occurrence_id IS NULL)
        OR (finite_session_id IS NOT NULL AND finite_lineup_id IS NOT NULL AND finite_occurrence_id IS NOT NULL AND channel_id IS NOT NULL))
);
CREATE UNIQUE INDEX watch_finite_occurrence ON watch_viewings(owner_id,finite_session_id,finite_lineup_id,finite_occurrence_id)
    WHERE finite_session_id IS NOT NULL;
CREATE UNIQUE INDEX watch_open_independent_item ON watch_viewings(owner_id,cursor_id,cursor_cycle,canonical_media_key)
    WHERE progress_policy='independent' AND NOT playback_closed;
CREATE UNIQUE INDEX watch_open_ordinary_item ON watch_viewings(owner_id,device_id,canonical_media_key)
    WHERE channel_id IS NULL AND device_id IS NOT NULL AND NOT playback_closed;
CREATE TABLE channel_item_progress (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    cursor_id uuid NOT NULL,
    cycle bigint NOT NULL CHECK(cycle>=0),
    canonical_media_key text NOT NULL,
    viewing_id uuid,
    position_ms bigint NOT NULL DEFAULT 0 CHECK(position_ms>=0),
    duration_ms bigint CHECK(duration_ms>0),
    is_completed boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    PRIMARY KEY(owner_id,cursor_id,cycle,canonical_media_key),
    FOREIGN KEY(owner_id,cursor_id) REFERENCES channel_shared_cursors(owner_id,cursor_id),
    FOREIGN KEY(owner_id,viewing_id) REFERENCES watch_viewings(owner_id,viewing_id)
);
CREATE TABLE channel_turn_item_states (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    turn_id uuid NOT NULL,
    occurrence_id uuid NOT NULL,
    viewing_id uuid NOT NULL,
    item_index smallint NOT NULL CHECK(item_index BETWEEN 0 AND 49),
    state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','completed','superseded')),
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    ordinary_revision_at_suspend bigint CHECK(ordinary_revision_at_suspend>=0),
    position_ms bigint NOT NULL DEFAULT 0 CHECK(position_ms>=0),
    duration_ms bigint CHECK(duration_ms>0),
    PRIMARY KEY(owner_id,turn_id,occurrence_id),
    UNIQUE(owner_id,turn_id,item_index),
    FOREIGN KEY(owner_id,turn_id) REFERENCES channel_turns(owner_id,turn_id),
    FOREIGN KEY(owner_id,viewing_id) REFERENCES watch_viewings(owner_id,viewing_id)
);

CREATE TABLE watch_ordinary_mutations (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    canonical_media_key text NOT NULL,
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    last_action_id uuid,
    last_viewing_id uuid,
    PRIMARY KEY(owner_id,canonical_media_key)
);
CREATE TABLE watch_events (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    event_id uuid NOT NULL,
    event_order bigint GENERATED ALWAYS AS IDENTITY,
    canonical_media_key text NOT NULL,
    media_id jsonb NOT NULL,
    kind text NOT NULL CHECK(kind IN ('completion','manual_watched','manual_unwatched','undo','baseline','legacy_watched','legacy_unwatched')),
    count_contribution smallint NOT NULL CHECK(count_contribution IN (0,1)),
    status_contribution boolean,
    viewing_id uuid,
    command_id uuid,
    undo_of uuid,
    undone_by uuid,
    ordinary_before jsonb,
    ordinary_after_revision bigint CHECK(ordinary_after_revision>=0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,event_id),
    UNIQUE(event_order),
    FOREIGN KEY(owner_id,viewing_id) REFERENCES watch_viewings(owner_id,viewing_id),
    FOREIGN KEY(owner_id,undo_of) REFERENCES watch_events(owner_id,event_id),
    FOREIGN KEY(owner_id,undone_by) REFERENCES watch_events(owner_id,event_id),
    CHECK((kind='completion')=(viewing_id IS NOT NULL)),
    CHECK((kind='undo')=(undo_of IS NOT NULL)),
    CHECK(kind NOT IN ('manual_watched','manual_unwatched') OR command_id IS NOT NULL)
);
CREATE UNIQUE INDEX watch_one_completion ON watch_events(owner_id,viewing_id) WHERE kind='completion';
CREATE UNIQUE INDEX watch_one_manual_target ON watch_events(owner_id,command_id,canonical_media_key)
    WHERE kind IN ('manual_watched','manual_unwatched');
CREATE UNIQUE INDEX watch_one_undo ON watch_events(owner_id,undo_of) WHERE kind='undo';
CREATE UNIQUE INDEX watch_one_baseline ON watch_events(owner_id,canonical_media_key) WHERE kind='baseline';
CREATE INDEX watch_latest_status ON watch_events(owner_id,canonical_media_key,event_order DESC)
    WHERE status_contribution IS NOT NULL AND undone_by IS NULL;
CREATE TABLE user_global_watch_state (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    canonical_media_key text NOT NULL CHECK(canonical_media_key ~ '^v1:tmdb:(movie:[1-9][0-9]*|episode:[1-9][0-9]*:[0-9]+:[0-9]+)$'),
    is_watched boolean NOT NULL DEFAULT false,
    completion_count bigint NOT NULL DEFAULT 0 CHECK(completion_count>=0),
    revision bigint NOT NULL DEFAULT 0 CHECK(revision>=0),
    latest_status_event_id uuid,
    last_completed_at bigint,
    PRIMARY KEY(owner_id,canonical_media_key),
    FOREIGN KEY(owner_id,latest_status_event_id) REFERENCES watch_events(owner_id,event_id) DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE watch_command_receipts (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    command_id uuid NOT NULL,
    request jsonb NOT NULL,
    request_hash text NOT NULL,
    response jsonb NOT NULL,
    policy_revision bigint NOT NULL,
    corpus_revision bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id,command_id)
);

-- Invalidation is only a cache fence. It does not touch ordinary timestamps or
-- ordinary mutation revisions, so independent completion cannot create Continue.
CREATE FUNCTION catalog_index_invalidate_global_watch() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE affected uuid;
BEGIN
    affected := CASE WHEN TG_OP='DELETE' THEN OLD.owner_id ELSE NEW.owner_id END;
    IF TG_OP='UPDATE' AND ROW(OLD.is_watched,OLD.completion_count,OLD.last_completed_at)
        IS NOT DISTINCT FROM ROW(NEW.is_watched,NEW.completion_count,NEW.last_completed_at) THEN RETURN NULL; END IF;
    INSERT INTO catalog_index_watch_sequence(account_id,sequence) VALUES(affected,1)
        ON CONFLICT(account_id) DO UPDATE SET sequence=catalog_index_watch_sequence.sequence+1;
    RETURN NULL;
END $$;
CREATE TRIGGER catalog_index_global_watch AFTER INSERT OR UPDATE OR DELETE ON user_global_watch_state
    FOR EACH ROW EXECUTE FUNCTION catalog_index_invalidate_global_watch();

-- History and identity bindings are immutable; execution/delivery state has its
-- own columns and rows. Source removal/archive must retain this dedup evidence.
CREATE FUNCTION personal_channel_identity_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='channel_turns' THEN
        IF NEW IS DISTINCT FROM OLD THEN RAISE EXCEPTION 'committed turn is immutable'; END IF;
    ELSIF ROW(NEW.owner_id,NEW.viewing_id,NEW.canonical_media_key,NEW.progress_policy,NEW.channel_id,
              NEW.cursor_id,NEW.cursor_cycle,NEW.finite_session_id,NEW.finite_lineup_id,NEW.finite_occurrence_id)
        IS DISTINCT FROM ROW(OLD.owner_id,OLD.viewing_id,OLD.canonical_media_key,OLD.progress_policy,OLD.channel_id,
              OLD.cursor_id,OLD.cursor_cycle,OLD.finite_session_id,OLD.finite_lineup_id,OLD.finite_occurrence_id) THEN
        RAISE EXCEPTION 'viewing identity is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER channel_turn_immutable BEFORE UPDATE ON channel_turns FOR EACH ROW EXECUTE FUNCTION personal_channel_identity_immutable();
CREATE TRIGGER watch_viewing_identity_immutable BEFORE UPDATE ON watch_viewings FOR EACH ROW EXECUTE FUNCTION personal_channel_identity_immutable();

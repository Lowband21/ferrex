-- Keep the published programme's saved place independent of every personal
-- session. Existing publications retain their per-account behaviour.
ALTER TABLE ferrex.channels
    ADD COLUMN shared_progress boolean NOT NULL DEFAULT false,
    ADD COLUMN shared_run jsonb,
    ADD COLUMN shared_position_ms bigint NOT NULL DEFAULT 0 CHECK (shared_position_ms >= 0),
    ADD CONSTRAINT channel_progress_author CHECK (
        (NOT shared_progress OR visibility <> 'private')
        AND (published_by IS NULL OR (shared_run IS NULL AND NOT shared_progress))
    );

CREATE FUNCTION ferrex.channel_shares_progress(programme uuid)
RETURNS boolean LANGUAGE sql STABLE STRICT AS $$
    SELECT shared_progress FROM ferrex.channels
    WHERE id=programme AND published_by IS NULL
$$;

-- A delayed final observation must retain the policy of the delivery that
-- issued it, even after the room has closed or the server has restarted.
ALTER TABLE ferrex.watch_viewings ADD COLUMN channel_screen jsonb;

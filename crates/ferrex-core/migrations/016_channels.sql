CREATE SCHEMA IF NOT EXISTS ferrex;

DO $$
DECLARE
    app_schema text;
BEGIN
    SELECT n.nspname
    INTO app_schema
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relname = 'libraries'
      AND c.relkind IN ('r', 'p')
      AND n.nspname IN ('ferrex', 'public')
    ORDER BY CASE WHEN n.nspname = 'ferrex' THEN 0 ELSE 1 END
    LIMIT 1;

    IF app_schema IS NULL THEN
        app_schema := 'ferrex';
    END IF;

    PERFORM set_config('search_path', format('%I, public', app_schema), false);
END $$;

-- Private channel aggregate documents use versioned Rust DTOs. The row locks below
-- serialize every command for one owner, including switching between channels.
CREATE TABLE channel_modes (
    owner_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    document jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE channels (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX channels_owner ON channels(owner_id, created_at, id);
CREATE TABLE channel_previews (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document jsonb NOT NULL,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX channel_previews_expiry ON channel_previews(expires_at);
CREATE TABLE channel_receipts (
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    command_id uuid NOT NULL,
    request jsonb NOT NULL,
    response jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner_id, command_id)
);
-- Receipts intentionally survive channel archive. Reusing a command ID can never
-- repeat an advance, even after a later definition edit or playback restart.

-- Session tails create new immutable versions; old accepted lineups survive edits.
CREATE TABLE channel_lineups (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX channel_lineups_owner ON channel_lineups(owner_id);

-- Accepted definitions/provenance outlive expiring previews and model artifacts.
CREATE TABLE channel_definition_versions (
    channel_id uuid NOT NULL,
    revision bigint NOT NULL CHECK(revision > 0),
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(channel_id, revision, owner_id)
);

-- Account/server scoped portable history. Recovery and discovery runs are untouched.
CREATE TABLE native_history_scopes (
    server_id uuid NOT NULL,
    account_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    epoch bigint NOT NULL DEFAULT 1 CHECK (epoch > 0),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    legacy_import_allowed boolean NOT NULL DEFAULT true,
    PRIMARY KEY (server_id, account_id)
);
CREATE TABLE native_history_entries (
    server_id uuid NOT NULL,
    account_id uuid NOT NULL,
    id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    record jsonb NOT NULL CHECK (jsonb_typeof(record) = 'object'),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (server_id, account_id, id),
    FOREIGN KEY (server_id, account_id) REFERENCES native_history_scopes ON DELETE CASCADE
);
CREATE INDEX native_history_page ON native_history_entries (server_id, account_id, revision DESC, id DESC);
CREATE TABLE native_history_tombstones (
    server_id uuid NOT NULL,
    account_id uuid NOT NULL,
    id uuid NOT NULL,
    revision bigint NOT NULL,
    PRIMARY KEY (server_id, account_id, id),
    FOREIGN KEY (server_id, account_id) REFERENCES native_history_scopes ON DELETE CASCADE
);
CREATE TABLE native_history_mutations (
    server_id uuid NOT NULL,
    account_id uuid NOT NULL,
    mutation_id uuid NOT NULL,
    payload_hash text NOT NULL,
    receipt jsonb NOT NULL CHECK (jsonb_typeof(receipt) = 'object'),
    PRIMARY KEY (server_id, account_id, mutation_id),
    FOREIGN KEY (server_id, account_id) REFERENCES native_history_scopes ON DELETE CASCADE
);
CREATE TABLE native_history_imports (
    server_id uuid NOT NULL,
    account_id uuid NOT NULL,
    source_id uuid NOT NULL,
    source_entry_id uuid NOT NULL,
    payload_hash text NOT NULL,
    PRIMARY KEY (server_id, account_id, source_id, source_entry_id),
    FOREIGN KEY (server_id, account_id) REFERENCES native_history_scopes ON DELETE CASCADE
);
-- Fences and hashes intentionally have no retention TTL. Receipts contain only
-- identity/outcome metadata, never portable record/query content.

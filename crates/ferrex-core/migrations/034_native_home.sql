-- Account overrides never share state with system shelf placements.
CREATE TABLE native_home_preferences (
 server_id uuid NOT NULL, account_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
 rows jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(rows)='array'),
 updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY(server_id,account_id)
);
CREATE TABLE native_home_layout_mutations (
 server_id uuid NOT NULL,account_id uuid NOT NULL,mutation_id uuid NOT NULL,
 payload_hash text NOT NULL,receipt jsonb NOT NULL,
 PRIMARY KEY(server_id,account_id,mutation_id),
 FOREIGN KEY(server_id,account_id) REFERENCES native_home_preferences ON DELETE CASCADE
);
CREATE TABLE native_home_copy_requests (
 server_id uuid NOT NULL,account_id uuid NOT NULL,request_id uuid NOT NULL,
 payload_hash text NOT NULL,row_key text NOT NULL,catalog_revision text NOT NULL,definition_revision text NOT NULL,
 collection_id uuid NOT NULL,
 PRIMARY KEY(server_id,account_id,request_id),
 FOREIGN KEY(server_id,account_id) REFERENCES native_home_preferences ON DELETE CASCADE
);
-- Deliberately no result FK: deleting a copied collection must not erase replay fences.

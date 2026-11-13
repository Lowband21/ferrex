-- One durable server override, separate from user preferences and provider budget state.
SET search_path TO ferrex, public;
CREATE TABLE discovery_model_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    model varchar(256),
    provider varchar(128),
    updated_at timestamptz,
    updated_by uuid,
    CHECK ((model IS NULL) = (provider IS NULL)),
    CHECK (model IS NULL OR (length(model) > 0 AND length(provider) > 0))
);
INSERT INTO discovery_model_settings (singleton) VALUES (true);

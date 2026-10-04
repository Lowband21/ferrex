-- Explicit comparison keeps the exact parent evidence packet and never changes
-- the default discovery provider or the parent result.
ALTER TABLE semantic_discovery_runs ADD COLUMN comparison jsonb;
ALTER TABLE semantic_discovery_runs ADD CONSTRAINT discovery_comparison_object
    CHECK (comparison IS NULL OR (jsonb_typeof(comparison) = 'object' AND refinement IS NULL AND NOT background));

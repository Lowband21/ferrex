-- Forward-only contract admission. Do not rewrite historical progress, proposal,
-- evaluation or paid-attempt payloads; their canonical identities remain intact.
ALTER TABLE ferrex.semantic_discovery_progress
    DROP CONSTRAINT semantic_discovery_progress_state_check;

ALTER TABLE ferrex.semantic_discovery_progress
    ADD CONSTRAINT semantic_discovery_progress_state_check CHECK (COALESCE(
        state->>'version' = '1'
        OR (
            jsonb_typeof(state) = 'object'
            AND state->'version' = '2'::jsonb
            AND jsonb_typeof(state->'policy') = 'object'
            AND state#>'{policy,version}' = '1'::jsonb
            AND jsonb_typeof(state#>'{policy,candidate_window}') = 'number'
            AND (state#>>'{policy,candidate_window}') ~ '^[0-9]+$'
            AND (state#>>'{policy,candidate_window}')::numeric BETWEEN 1 AND 4096
            AND jsonb_typeof(state#>'{policy,research_requests_per_operation}') = 'number'
            AND (state#>>'{policy,research_requests_per_operation}') ~ '^[0-9]+$'
            AND (state#>>'{policy,research_requests_per_operation}')::numeric BETWEEN 0 AND 64
            AND jsonb_typeof(state->'research_allocations') = 'object'
            AND jsonb_typeof(state->'operation_policies') = 'object'
        ), false
    ));

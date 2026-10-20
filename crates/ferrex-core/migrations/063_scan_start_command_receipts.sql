-- Caller-scoped Start admission survives lost acknowledgements and terminal
-- cache eviction. Existing library_scan_runs remains the lifecycle authority.
CREATE TABLE scan_start_command_receipts (
    caller_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    command_id uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    mode varchar(32) NOT NULL CHECK (mode IN ('manual','maintenance','resume')),
    scan_id uuid NOT NULL REFERENCES library_scan_runs(scan_id) ON DELETE CASCADE,
    disposition varchar(16) NOT NULL CHECK (disposition IN ('created','reused')),
    admitted_status varchar(32) NOT NULL CHECK (
        admitted_status IN ('pending','running','paused')
    ),
    admitted_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (caller_id, command_id),
    CHECK (command_id <> '00000000-0000-0000-0000-000000000000'::uuid)
);

CREATE INDEX scan_start_command_receipts_run
    ON scan_start_command_receipts (scan_id);
CREATE INDEX scan_start_command_receipts_library
    ON scan_start_command_receipts (library_id);

COMMENT ON TABLE scan_start_command_receipts IS
    'Immutable caller/command to original scan admission, not a replay queue. Missing historical receipts stay unknown.';

CREATE FUNCTION protect_scan_start_command_receipt() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Scan Start admission receipts are immutable';
END;
$$;

CREATE TRIGGER scan_start_command_receipt_immutable
    BEFORE UPDATE ON scan_start_command_receipts
    FOR EACH ROW EXECUTE FUNCTION protect_scan_start_command_receipt();

-- Exact follow-up lineage lets a manual run join active watcher work before
-- or after that worker publishes descendants. Correlation cohorts are not
-- ownership: unrelated jobs with the same older correlation stay excluded.
CREATE TABLE orchestrator_job_children (
    parent_job_id uuid NOT NULL REFERENCES orchestrator_jobs(id) ON DELETE CASCADE,
    child_job_id uuid NOT NULL REFERENCES orchestrator_jobs(id) ON DELETE CASCADE,
    PRIMARY KEY (parent_job_id, child_job_id),
    CHECK (parent_job_id <> child_job_id)
);

CREATE INDEX orchestrator_job_children_child
    ON orchestrator_job_children (child_job_id);

COMMENT ON TABLE orchestrator_job_children IS
    'Exact durable follow-up edges for transitive scan ownership, serialized with run enrollment.';

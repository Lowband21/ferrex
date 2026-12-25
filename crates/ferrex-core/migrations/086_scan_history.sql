-- The history of scans is read from the database. A run therefore keeps what it
-- came to, and scheduled sweeps get a row of their own.
ALTER TABLE ferrex.library_scan_runs
    -- Unknown for runs that ended before these columns existed.
    ADD COLUMN validated_items bigint CHECK (validated_items >= 0),
    ADD COLUMN known_unchanged_items bigint CHECK (known_unchanged_items >= 0),
    ADD COLUMN skipped_items bigint CHECK (skipped_items >= 0),
    -- What people should know about single paths, as the API returns it.
    ADD COLUMN reason_details jsonb NOT NULL DEFAULT '[]'::jsonb,
    -- A sweep that ends exactly like the one before takes its place. This
    -- counts how many there were, and started_at stays that of the first.
    ADD COLUMN repeats integer NOT NULL DEFAULT 1 CHECK (repeats > 0),
    DROP CONSTRAINT library_scan_runs_mode_check,
    -- A scheduled sweep belongs to the maintenance scheduler. Nobody can start,
    -- pause or cancel it, and it is not restored as a scan after a restart.
    ADD CONSTRAINT library_scan_runs_mode_check CHECK (
        mode IN ('manual','maintenance','resume','scheduled')
    );

CREATE INDEX library_scan_runs_history
    ON ferrex.library_scan_runs (terminal_at DESC, scan_id DESC)
    WHERE terminal_at IS NOT NULL;

-- Jobs name their run by its correlation.
CREATE INDEX library_scan_runs_correlation
    ON ferrex.library_scan_runs (correlation_id);

-- What a folder scan came to: its outcome, and the paths it left out on
-- purpose. Without it a restarted server would count every folder as changed.
ALTER TABLE ferrex.orchestrator_jobs ADD COLUMN folder_result jsonb;

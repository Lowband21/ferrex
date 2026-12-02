-- TMDb can give distinct companies the same display name. Keep both credits,
-- while retaining the uniqueness of an identical credit with a missing ID.
ALTER TABLE ferrex.series_production_companies
    DROP CONSTRAINT series_production_companies_pkey,
    ADD CONSTRAINT series_production_company_identity
        UNIQUE NULLS NOT DISTINCT (series_id, name, company_id);

-- Reopen the folders from imports that rolled back on the old constraint.
-- Schedule the show before its seasons so episode matching can use its identity.
UPDATE ferrex.scan_cursors AS c
SET listing_hash = '',
    last_scan_at = LEAST(c.last_scan_at, NOW() - CASE
        WHEN c.folder_path_norm = s.series_root_path THEN INTERVAL '2 days'
        ELSE INTERVAL '1 day'
    END)
FROM ferrex.series_scan_state AS s
WHERE s.status = 'failed'
  AND s.series_id IS NULL
  AND strpos(s.failure_reason, 'series_production_companies_pkey') > 0
  AND c.library_id = s.library_id
  AND (c.folder_path_norm = s.series_root_path
       OR starts_with(c.folder_path_norm, s.series_root_path || '/'));

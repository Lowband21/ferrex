-- Enrollment shares the existing preference scope and layout CAS. Selected rows
-- remain exclusively in rows[].hidden; there is no duplicate selection set.
ALTER TABLE native_home_preferences ADD COLUMN suggestion_enrollment text NOT NULL DEFAULT 'pending'
    CHECK (suggestion_enrollment IN ('pending', 'skipped', 'configured'));
-- Preserve established non-operational overrides, including saved zero choices
-- and retired definitions. A Continue watching-only layout is not enrollment.
UPDATE native_home_preferences p SET suggestion_enrollment = 'configured'
WHERE EXISTS (
    SELECT 1 FROM jsonb_array_elements(p.rows) AS preference
    WHERE preference->>'row_key' <> 'continue_watching'
);

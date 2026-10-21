-- Keep the latest HTTP replay identity separate from actual native facts.
-- Live observations may advance the canonical snapshot without consuming an
-- HTTP publication sequence. Exactly one bounded receipt per receiver suffices.
SET search_path TO ferrex, public;
ALTER TABLE companion_connected_states ADD COLUMN publication_receipt jsonb;
UPDATE companion_connected_states SET publication_receipt=snapshot;
ALTER TABLE companion_connected_states ADD CONSTRAINT companion_publication_receipt_object
 CHECK(publication_receipt IS NULL OR jsonb_typeof(publication_receipt)='object');

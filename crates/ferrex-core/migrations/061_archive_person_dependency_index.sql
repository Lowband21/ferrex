-- Shared-person archive invalidation resolves canonical UUID credit backlinks.
-- The provider-ID index from migration029 cannot serve this lookup. Without a UUID index,
-- each person upsert scans the complete rich-credit corpus while its metadata
-- transaction retains the catalog epoch, delaying publication and prepared reads.
CREATE INDEX media_credit_entries_person_id_idx ON media_credit_entries(person_id);

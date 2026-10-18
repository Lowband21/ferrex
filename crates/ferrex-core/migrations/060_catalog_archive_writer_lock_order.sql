-- Source row triggers update archive_publications before AFTER STATEMENT
-- catalog invalidation. Multi-statement writers could therefore hold an
-- archive row while waiting for the catalog epoch, opposite a writer that
-- already held the epoch and next needed that archive row. The epoch blocks
-- prepared reads too, so these cycles stalled Home/Browse during rediscovery.
-- Keep the same transactional epoch and archive invalidation semantics, but
-- acquire the epoch before source rows or archive publication rows are touched.
CREATE FUNCTION catalog_archive_writer_fence() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM sequence FROM catalog_index_state FOR UPDATE;
    RETURN NULL;
END $$;

DO $$
DECLARE source regclass;
BEGIN
    FOR source IN
        SELECT DISTINCT tgrelid::regclass FROM pg_trigger
        WHERE tgfoid='archive_source_changed()'::regprocedure
          AND NOT tgisinternal
        UNION SELECT 'libraries'::regclass
    LOOP
        -- libraries' catalog_index_library_authority_fence must run first:
        -- account/corpus authority -> catalog epoch -> sources -> archive.
        EXECUTE format(
            'CREATE TRIGGER zz_catalog_archive_writer_fence BEFORE INSERT OR UPDATE OR DELETE ON %s FOR EACH STATEMENT EXECUTE FUNCTION catalog_archive_writer_fence()',
            source
        );
    END LOOP;
END $$;

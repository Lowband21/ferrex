# Scanner runtime

The [supervisor](supervisor.rs) runs workers in the server process. They lease work from `QueueService` and report lifecycle events on the [event bus](event_bus.rs). The [job definitions](../job.rs) cover folder scans, series and episode matching, media analysis, metadata, indexing, images and transcript extraction.

## Processing a job

1. A ready job becomes eligible at `available_at`. Its deduplication key prevents a second active row while the work is ready, deferred or leased.
2. The [task graph](task_graph.rs) renews the lease during dispatch. A dispatch deadline bounds each attempt. A timeout ends renewal and is retryable.
3. The worker reports the result. Retryable failures use backoff. Housekeeping checks for expired leases so interrupted work can resume.
4. A library scan tracks downstream work before reporting completion. The folder cursor lets a later scan recognize unchanged listings.

See [scanner contracts and tests](../BOUNDARY_CONTRACTS.md) for queue accounting, dependency ordering and completion. Run the [core test kit](../../../../../tests/README.md) or [server regressions](../../../../../../ferrex-server/tests/README.md) after a change.

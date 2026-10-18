//! Both transports stop accepting immediately and bound long-lived HTTP bodies.
use std::{future::Future, io, net::SocketAddr, time::Duration};
use tokio_util::sync::CancellationToken;

/// Unlike #[tokio::main]'s implicit drop, this process boundary cannot wait
/// forever for an OS call inside spawn_blocking. Call only after async owners
/// have been canceled/joined. Remaining blocking work is explicitly unfinished;
/// this does not interrupt that IO, acknowledge events or finish durable scans.
pub fn run_with_bounded_runtime<F: Future>(
    application: F,
    runtime_grace: Duration,
) -> io::Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(application);
    let start = std::time::Instant::now();
    tracing::info!(
        phase = "runtime",
        grace_ms = runtime_grace.as_millis() as u64,
        watcher_owners =
            ferrex_core::domain::scan::fs_watch::pending_watch_io(),
        "server shutdown phase started"
    );
    runtime.shutdown_timeout(runtime_grace);
    let remaining = ferrex_core::domain::scan::fs_watch::pending_watch_io();
    if remaining > 0 {
        tracing::warn!(
            phase = "runtime",
            pending_watcher_owners = remaining,
            elapsed_ms = start.elapsed().as_millis() as u64,
            "runtime wait bounded; watcher OS IO unfinished at process exit; durable work is not marked complete"
        );
    } else {
        tracing::info!(
            phase = "runtime",
            elapsed_ms = start.elapsed().as_millis() as u64,
            "server runtime shutdown wait returned"
        );
    }
    Ok(result)
}

pub async fn serve_with_shutdown(
    server: impl Future<Output = io::Result<()>>,
    handle: axum_server::Handle<SocketAddr>,
    shutdown: CancellationToken,
    drain_timeout: Duration,
) -> io::Result<()> {
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        _ = shutdown.cancelled() => {
            tracing::info!(phase = "http", grace_ms = drain_timeout.as_millis() as u64,
                "server shutdown phase started");
            // The handle closes active connections after the deadline. Dropping
            // an axum::serve future alone would leave its connection tasks alive.
            handle.graceful_shutdown(Some(drain_timeout));
            server.await
        }
    };
    shutdown.cancel();
    // Cover early serving errors as well as completed graceful drains.
    handle.shutdown();
    tracing::info!(phase = "http", "server shutdown phase finished");
    result
}

//! Both transports stop accepting immediately and bound long-lived HTTP bodies.
use crate::infra::{app_state::AppState, health};
use std::{
    future::Future,
    io,
    net::SocketAddr,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

static AGAIN: AtomicBool = AtomicBool::new(false);

/// Stops the server in good order, so that it starts again in its place.
pub async fn start_again(state: &AppState) {
    AGAIN.store(true, Ordering::Release);
    health::tell_again(state.settings_store().home()).await;
    state.context().shutdown_token().cancel();
}

/// Puts a new server in the place of this process if somebody asked for one.
/// Whatever watches the process sees the same one go on. Call it last.
pub fn start_again_if_asked() -> io::Result<()> {
    if !AGAIN.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut again = std::process::Command::new(std::env::current_exe()?);
    again.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    return Err(std::os::unix::process::CommandExt::exec(&mut again));
    #[cfg(not(unix))]
    again.spawn().map(drop)
}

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

/// The ordinary streaming response owns its reader for the application lifetime.
pub(crate) fn stream_body<R>(
    reader: R,
    shutdown: CancellationToken,
) -> axum::body::Body
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let stream = futures::StreamExt::take_until(
        tokio_util::io::ReaderStream::new(reader),
        shutdown.cancelled_owned(),
    );
    axum::body::Body::from_stream(stream)
}

/// [`stream_body`] with an explicit read size per body frame, for bodies whose
/// size makes the 4 KiB `ReaderStream` default needlessly chatty. Shutdown
/// semantics are identical.
pub(crate) fn stream_body_with_capacity<R>(
    reader: R,
    shutdown: CancellationToken,
    capacity: usize,
) -> axum::body::Body
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let stream = futures::StreamExt::take_until(
        tokio_util::io::ReaderStream::with_capacity(reader, capacity),
        shutdown.cancelled_owned(),
    );
    axum::body::Body::from_stream(stream)
}

#[cfg(test)]
mod response_tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    #[tokio::test]
    async fn shutdown_releases_backpressured_real_http_media_response() {
        let shutdown = CancellationToken::new();
        let reader_shutdown = shutdown.clone();
        let router = axum::Router::new().route(
            "/synthetic",
            axum::routing::get(move || {
                let shutdown = reader_shutdown.clone();
                async move {
                    axum::response::Response::builder()
                        .header("content-length", 128_u64 * 1024 * 1024)
                        .body(stream_body(
                            tokio::io::repeat(0).take(128 * 1024 * 1024),
                            shutdown,
                        ))
                        .unwrap()
                }
            }),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = axum_server::Handle::new();
        let server = axum_server::from_tcp(listener)
            .unwrap()
            .handle(handle.clone())
            .serve(router.into_make_service());
        let mut serving = tokio::spawn(serve_with_shutdown(
            server,
            handle.clone(),
            shutdown.clone(),
            Duration::from_secs(5),
        ));
        let response = reqwest::Client::new()
            .get(format!("http://{addr}/synthetic"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        // An idle real client leaves a body larger than TCP/HTTP buffering.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = std::time::Instant::now();
        shutdown.cancel();
        let result =
            tokio::time::timeout(Duration::from_millis(500), &mut serving)
                .await;
        if result.is_err() {
            handle.shutdown();
            let _ = serving.await;
        }
        drop(response);
        assert!(
            result.is_ok(),
            "backpressured media response retained real HTTP drain: {:?}",
            start.elapsed()
        );
    }
}

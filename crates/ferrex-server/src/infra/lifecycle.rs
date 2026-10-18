//! Both transports stop accepting immediately and bound long-lived HTTP bodies.
use std::{future::Future, io, net::SocketAddr, time::Duration};
use tokio_util::sync::CancellationToken;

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
            // The handle closes active connections after the deadline. Dropping
            // an axum::serve future alone would leave its connection tasks alive.
            handle.graceful_shutdown(Some(drain_timeout));
            server.await
        }
    };
    shutdown.cancel();
    // Cover early serving errors as well as completed graceful drains.
    handle.shutdown();
    result
}

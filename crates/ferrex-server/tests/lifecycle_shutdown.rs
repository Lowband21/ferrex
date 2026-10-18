use axum::{Router, body::Body, routing::get};
use ferrex_server::infra::lifecycle::serve_with_shutdown;
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct BodyOwner(Arc<Notify>);
impl Drop for BodyOwner {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

async fn streaming_server(
    grace: Duration,
) -> (
    SocketAddr,
    CancellationToken,
    Arc<Notify>,
    Arc<Notify>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let release = Arc::new(Notify::new());
    let dropped = Arc::new(Notify::new());
    let route_release = release.clone();
    let route_dropped = dropped.clone();
    let router = Router::new().route(
        "/stream",
        get(move || {
            let release = route_release.clone();
            let dropped = route_dropped.clone();
            async move {
                Body::from_stream(async_stream::stream! {
                    let _owner = BodyOwner(dropped);
                    yield Ok::<_, Infallible>("started");
                    release.notified().await;
                    yield Ok::<_, Infallible>("finished");
                })
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = axum_server::Handle::new();
    let cancel = CancellationToken::new();
    let task = tokio::spawn(serve_with_shutdown(
        axum_server::Server::from_listener(listener)
            .handle(handle.clone())
            .serve(router.into_make_service_with_connect_info::<SocketAddr>()),
        handle,
        cancel.clone(),
        grace,
    ));
    (addr, cancel, release, dropped, task)
}

#[tokio::test]
async fn active_long_lived_body_is_closed_after_drain_deadline() {
    let (addr, cancel, _release, dropped, task) =
        streaming_server(Duration::from_millis(100)).await;
    let mut response =
        reqwest::get(format!("http://{addr}/stream")).await.unwrap();
    assert_eq!(response.chunk().await.unwrap().unwrap(), "started");
    let start = tokio::time::Instant::now();
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("long-lived response must not hold shutdown open")
        .unwrap()
        .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(100));
    tokio::time::timeout(Duration::from_secs(1), dropped.notified())
        .await
        .expect("connection body must be dropped, not detached");
    assert!(response.chunk().await.is_err());
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn normal_response_finishes_during_grace_period() {
    let (addr, cancel, release, dropped, mut task) =
        streaming_server(Duration::from_secs(2)).await;
    let mut response =
        reqwest::get(format!("http://{addr}/stream")).await.unwrap();
    assert_eq!(response.chunk().await.unwrap().unwrap(), "started");
    cancel.cancel();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut task)
            .await
            .is_err()
    );
    release.notify_one();
    assert_eq!(response.text().await.unwrap(), "finished");
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    dropped.notified().await;
}

#[tokio::test]
async fn serving_error_cancels_background_owner() {
    let cancel = CancellationToken::new();
    let result = serve_with_shutdown(
        async { Err(std::io::Error::other("listener failed")) },
        axum_server::Handle::new(),
        cancel.clone(),
        Duration::from_secs(1),
    )
    .await;
    assert!(result.is_err());
    assert!(cancel.is_cancelled());
}

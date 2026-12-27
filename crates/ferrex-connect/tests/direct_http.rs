//! HTTP behavior across real QUIC sockets, including failure and cancellation.
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{State, WebSocketUpgrade},
    http::{HeaderMap, Response, StatusCode},
    routing::get,
};
use ferrex_connect::{
    Bridge, BridgePath, BridgeStatus, ConnectionDescriptor, PathAcquisition,
    PathTiming, direct_endpoint,
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use iroh::{Endpoint, SecretKey, TransportAddr};
use tokio::net::UdpSocket;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

#[path = "direct_http/playback.rs"]
mod playback;

#[derive(Clone, Default)]
struct StateData {
    revoked: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    streams: Arc<AtomicUsize>,
    audio_resumes: Arc<AtomicUsize>,
    identities: Arc<AtomicUsize>,
    refuse: Arc<AtomicUsize>,
    hold_identity: Arc<AtomicBool>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    current: Arc<std::sync::Mutex<Option<ferrex_connect::Connection>>>,
}

struct Server {
    endpoint: Endpoint,
    descriptor: ConnectionDescriptor,
    cancel: CancellationToken,
    tasks: TaskTracker,
    state: StateData,
}

impl Server {
    async fn start() -> Self {
        Self::bind("127.0.0.1:0").await
    }
    async fn bind(address: &str) -> Self {
        let endpoint = direct_endpoint(
            SecretKey::generate(),
            address.parse().unwrap(),
            false,
            None,
        )
        .await
        .unwrap();
        let address = endpoint
            .addr()
            .addrs
            .iter()
            .find_map(|a| {
                if let TransportAddr::Ip(ip) = a {
                    Some(*ip)
                } else {
                    None
                }
            })
            .unwrap();
        let descriptor = ConnectionDescriptor {
            version: 1,
            server_id: Uuid::new_v4(),
            endpoint_key: endpoint.id().to_string(),
            addresses: vec![address.to_string()],
            directory_url: None,
            relay_url: None,
        };
        let identity = serde_json::json!({"version":1,"server_id":descriptor.server_id,"endpoint_key":descriptor.endpoint_key});
        let state = StateData::default();
        let app = Router::new()
            .route(
                "/.well-known/ferrex-connect",
                get(move |State(state): State<StateData>| {
                    let identity = identity.clone();
                    async move {
                        state.identities.fetch_add(1, Ordering::SeqCst);
                        if state.hold_identity.load(Ordering::SeqCst) {
                            state.entered.notify_one();
                            state.release.notified().await;
                        }
                        axum::Json(identity)
                    }
                }),
            )
            .route("/file", get(file))
            .route("/api/v1/setup/status", get(|| async { "ready" }))
            .route(
                "/api/v1/users/me",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(1800)).await;
                    "slow answer"
                }),
            )
            .route("/api/v1/users/me/content-access", get(interrupted))
            .route(
                "/peer-502",
                get(|| async {
                    (
                        StatusCode::BAD_GATEWAY,
                        [("x-ferrex-direct-unavailable", "1")],
                    )
                }),
            )
            .route(
                "/redirect",
                get(|| async { axum::response::Redirect::temporary("/file") }),
            )
            .route("/api/v1/stream/{id}", get(playback::stream))
            .route("/api/v1/stream/{id}/ticket", get(interrupted))
            .route(
                "/interrupted",
                get(interrupted).head(interrupted).post(interrupted),
            )
            .route("/slow", get(slow))
            .route("/socket", get(socket))
            .with_state(state.clone());
        let cancel = CancellationToken::new();
        let tasks = TaskTracker::new();
        let ep = endpoint.clone();
        let current = state.current.clone();
        let refuse = state.refuse.clone();
        let stop = cancel.clone();
        let tracker = tasks.clone();
        tasks.spawn(async move {
            loop {
                let incoming = tokio::select! { biased; _ = stop.cancelled() => break, incoming = ep.accept() => match incoming {Some(i) => i,None => break} };
                if refuse.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
                    incoming.refuse();
                    continue;
                }
                let app = app.clone();
                let current = current.clone();
                let stop = stop.clone();
                let children = tracker.clone();
                tracker.spawn(async move {
                    let connection = tokio::select! { _ = stop.cancelled() => return, c = incoming => match c {Ok(c) => c,Err(_) => return} };
                    *current.lock().unwrap() = Some(connection.clone());
                    loop {
                        let stream = tokio::select! { _ = stop.cancelled() => break, s = connection.accept_bi() => match s {Ok(s) => s,Err(_) => break} };
                        let app = app.clone();
                        let stop = stop.clone();
                        children.spawn(async move {
                            tokio::select! {
                                _ = stop.cancelled() => {},
                                _ = hyper::server::conn::http1::Builder::new().serve_connection(
                                    TokioIo::new(tokio::io::join(stream.1, stream.0)), TowerToHyperService::new(app)
                                ).with_upgrades() => {},
                            }
                        });
                    }
                });
            }
        });
        Self {
            endpoint,
            descriptor,
            cancel,
            tasks,
            state,
        }
    }
    async fn close(self) {
        self.cancel.cancel();
        self.endpoint.close().await;
        self.tasks.close();
        self.tasks.wait().await;
    }
}

async fn interrupted(State(state): State<StateData>) -> &'static str {
    if state.requests.fetch_add(1, Ordering::SeqCst) == 0 {
        state
            .current
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .close(0u32.into(), b"before headers");
        // No response can race the injected connection loss.
        return std::future::pending().await;
    }
    "recovered"
}

async fn file(
    State(state): State<StateData>,
    headers: HeaderMap,
) -> Response<Body> {
    state.requests.fetch_add(1, Ordering::SeqCst);
    if state.revoked.load(Ordering::SeqCst)
        || headers.get("authorization").and_then(|h| h.to_str().ok())
            != Some("Bearer fixture")
    {
        return Response::builder().status(401).body(Body::empty()).unwrap();
    }
    if headers.get("range").and_then(|h| h.to_str().ok()) == Some("bytes=4-7") {
        Response::builder()
            .status(206)
            .header("content-range", "bytes 4-7/16")
            .header("accept-ranges", "bytes")
            .body(Body::from("4567"))
            .unwrap()
    } else {
        Response::builder()
            .body(Body::from("0123456789abcdef"))
            .unwrap()
    }
}

struct Active(Arc<AtomicUsize>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
async fn slow(State(state): State<StateData>) -> Body {
    state.streams.fetch_add(1, Ordering::SeqCst);
    let stream = futures_util::stream::unfold(
        Active(state.streams),
        |active| async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Some((
                Ok::<_, std::io::Error>(bytes::Bytes::from(vec![42; 8192])),
                active,
            ))
        },
    );
    Body::from_stream(stream)
}

async fn socket(ws: WebSocketUpgrade) -> axum::response::Response {
    ws.on_upgrade(|mut socket| async move {
        while let Some(Ok(message)) = socket.next().await {
            if socket.send(message).await.is_err() {
                break;
            }
        }
    })
}

fn observe_paths(bridge: &Bridge) -> std::sync::mpsc::Receiver<PathTiming> {
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(bridge.observe_paths(
        || 1,
        move |_, value| {
            let _ = tx.send(value);
        }
    ));
    assert!(!bridge.observe_paths(|| 1, |_, _| panic!("observer replaced")));
    rx
}

#[tokio::test]
async fn a_live_bridge_samples_each_wait_under_its_own_recording() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let calls = AtomicUsize::new(0);
    assert!(bridge.observe_paths(
        move || [1, 0, 2][calls.fetch_add(1, Ordering::SeqCst)],
        move |revision, timing| {
            let _ = tx.send((revision, timing.acquisition));
        }
    ));
    for _ in 0..3 {
        bridge.connect().await.unwrap();
    }
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        vec![(1, PathAcquisition::Dial), (2, PathAcquisition::Reuse)]
    );
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn concurrent_callers_share_one_dial_and_the_rest_reuse_it() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let timings = observe_paths(&bridge);
    let (a, b, c) =
        tokio::join!(bridge.connect(), bridge.connect(), bridge.connect());
    a.unwrap();
    b.unwrap();
    c.unwrap();
    let observed: Vec<_> = timings.try_iter().collect();
    assert_eq!(observed.len(), 3);
    assert!(observed.iter().all(|t| t.succeeded));
    let count =
        |kind| observed.iter().filter(|t| t.acquisition == kind).count();
    assert_eq!(count(PathAcquisition::Dial), 1);
    assert_eq!(count(PathAcquisition::Reuse), 2);
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
    bridge.close().await;
    server.close().await;
}

/// The desktop artwork loader can issue a page of 128 concurrent requests.
/// Its HTTP pool can retain all the idle local sockets while other pools
/// still need a route for playback, controls and access checks.
#[tokio::test]
async fn a_busy_library_does_not_reset_requests_or_starve_a_separate_player_pool()
 {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let client = || {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .retry(reqwest::retry::never())
            .build()
            .unwrap()
    };
    let art = client();
    let player = client();
    let url = format!("{}/file", bridge.base_url());
    let fetch = |pool: &reqwest::Client| {
        let get = pool
            .get(&url)
            .bearer_auth("fixture")
            .header("range", "bytes=4-7");
        async move {
            let response = get.send().await?.error_for_status()?;
            response.bytes().await
        }
    };
    let reads =
        futures_util::future::join_all((0..128).map(|_| fetch(&art))).await;
    let handled = reads
        .iter()
        .filter(|result| result.as_deref().ok() == Some(b"4567"))
        .count();
    let playback = fetch(&player).await;
    println!(
        "library burst finished {handled}/128, independent playback succeeded = {}",
        playback.is_ok()
    );
    assert_eq!(handled, 128);
    assert_eq!(playback.unwrap().as_ref(), b"4567");
    // The last sockets may be ineligible for reuse, but HTTP upgrades
    // must still work while the artwork pool holds on to its own sockets.
    let url =
        format!("{}/socket", bridge.base_url()).replacen("http:", "ws:", 1);
    let (mut socket, _) = tokio::time::timeout(
        Duration::from_secs(4),
        tokio_tungstenite::connect_async(url),
    )
    .await
    .unwrap()
    .unwrap();
    let ping = tokio_tungstenite::tungstenite::Message::Text("playing".into());
    socket.send(ping.clone()).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        ping
    );
    drop(socket);
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 129);
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn an_interrupted_read_recovers_without_replaying_a_write_or_body() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    let url = format!("{}/interrupted", bridge.base_url());
    let restored = client.get(&url).send().await.unwrap();
    assert_eq!(restored.status(), StatusCode::OK);
    assert_eq!(restored.text().await.unwrap(), "recovered");
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 2);
    for request in [
        client.get(format!(
            "{}/api/v1/stream/{}/ticket",
            bridge.base_url(),
            Uuid::new_v4()
        )),
        client.post(&url).body("change"),
        client.get(&url).body("input"),
        client
            .get(&url)
            .header("connection", "upgrade")
            .header("upgrade", "websocket"),
    ] {
        server.state.requests.store(0, Ordering::SeqCst);
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(server.state.requests.load(Ordering::SeqCst), 1);
    }
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn an_interrupted_identity_exchange_gets_one_fresh_handshake_before_dispatch()
 {
    for interrupt_twice in [false, true] {
        let server = Server::start().await;
        server.state.hold_identity.store(true, Ordering::SeqCst);
        let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let request = client
            .get(format!("{}/file", bridge.base_url()))
            .bearer_auth("fixture")
            .send();
        tokio::pin!(request);
        for cut in 0..=usize::from(interrupt_twice) {
            tokio::select! {
                _ = server.state.entered.notified() => {},
                _ = &mut request => panic!("request ended before identity check"),
            }
            assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
            if cut == 0 && !interrupt_twice {
                server.state.hold_identity.store(false, Ordering::SeqCst);
            }
            let old = server.state.current.lock().unwrap().take().unwrap();
            old.close(0u32.into(), b"interrupted verification");
        }
        let response = request.await.unwrap();
        assert_eq!(server.state.identities.load(Ordering::SeqCst), 2);
        if interrupt_twice {
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            assert_eq!(bridge.status(), BridgeStatus::Unavailable);
            assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
        } else {
            assert_eq!(
                response.bytes().await.unwrap().as_ref(),
                b"0123456789abcdef"
            );
            assert_eq!(bridge.status(), BridgeStatus::Direct);
            assert_eq!(server.state.requests.load(Ordering::SeqCst), 1);
        }
        bridge.close().await;
        server.close().await;
    }
}

#[tokio::test]
async fn simultaneous_failures_share_one_identity_result() {
    let server = Server::start().await;
    let mut descriptor = server.descriptor.clone();
    descriptor.server_id = Uuid::new_v4();
    let bridge = Bridge::start(descriptor).await.unwrap();
    let results =
        futures_util::future::join_all((0..24).map(|_| bridge.connect())).await;
    for result in results {
        assert!(result.unwrap_err().is::<ferrex_connect::IdentityMismatch>());
    }
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    assert_eq!(bridge.status(), BridgeStatus::IdentityMismatch);
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn a_cancelled_waiter_does_not_abandon_a_shared_attempt() {
    let server = Server::start().await;
    server.state.hold_identity.store(true, Ordering::SeqCst);
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let mut status = bridge.subscribe();
    tokio::select! {
        _ = server.state.entered.notified() => {},
        result = bridge.connect() => panic!("premature completion: {result:?}"),
        _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("identity did not start"),
    }
    server.state.release.notify_one();
    tokio::time::timeout(
        Duration::from_secs(2),
        status.wait_for(|s| *s == BridgeStatus::Direct),
    )
    .await
    .expect("cancelled dial left the bridge stuck")
    .unwrap();
    bridge.connect().await.unwrap();
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn loss_warms_one_verified_replacement_until_the_next_request() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let timings = observe_paths(&bridge);
    bridge.connect().await.unwrap();
    let close_peer = || {
        server
            .state
            .current
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .close(0u32.into(), b"fixture disconnect");
    };
    let mut status = bridge.subscribe();
    server.state.hold_identity.store(true, Ordering::SeqCst);
    close_peer();
    tokio::time::timeout(
        Duration::from_secs(2),
        server.state.entered.notified(),
    )
    .await
    .expect("recovery depended on another HTTP request");
    server.state.hold_identity.store(false, Ordering::SeqCst);
    server.state.release.notify_one();
    tokio::time::timeout(
        Duration::from_secs(2),
        status.wait_for(|s| *s == BridgeStatus::Direct),
    )
    .await
    .unwrap()
    .unwrap();
    close_peer();
    tokio::time::timeout(
        Duration::from_secs(2),
        status.wait_for(|s| *s == BridgeStatus::Unavailable),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 2);
    bridge.connect().await.unwrap();
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 3);
    // A failed or unused warm route must not make a later acquisition
    // appear to be a cold start.
    use PathAcquisition::{Dial, Redial};
    assert_eq!(
        timings
            .try_iter()
            .map(|t| t.acquisition)
            .collect::<Vec<_>>(),
        [Dial, Redial, Redial]
    );
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn range_authentication_and_revocation_survive_the_bridge() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let timings = observe_paths(&bridge);
    let client = reqwest::Client::new();
    let url = format!("{}/file", bridge.base_url());
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    let response = client
        .get(&url)
        .bearer_auth("fixture")
        .header("range", "bytes=4-7")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.headers()["content-range"], "bytes 4-7/16");
    assert_eq!(response.text().await.unwrap(), "4567");
    assert_eq!(bridge.status(), BridgeStatus::Direct);
    assert!(bridge.transferred().received > 4);
    server.state.revoked.store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .get(&url)
            .bearer_auth("fixture")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    bridge.close().await;
    assert!(bridge.connect().await.is_err());
    let observed: Vec<_> = timings.try_iter().collect();
    // Transport success carries no fact about server authorization.
    assert!(
        observed
            .iter()
            .all(|t| t.succeeded && t.elapsed_ms <= 600_000)
    );
    use PathAcquisition::{Dial, Reuse};
    assert_eq!(
        observed.iter().map(|t| t.acquisition).collect::<Vec<_>>(),
        [Dial, Reuse, Reuse]
    );
    server.close().await;
}

#[tokio::test]
async fn loopback_access_requires_secret_host_and_native_request() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let client = reqwest::Client::new();
    let local = url::Url::parse(bridge.base_url()).unwrap();
    for request in [
        client.get(format!("http://{}/file", local.authority())),
        client
            .get(format!("{}/file", bridge.base_url()))
            .header("origin", "https://example.org"),
        client
            .get(format!("{}/file", bridge.base_url()))
            .header("host", "untrusted.example"),
    ] {
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::BAD_GATEWAY
        );
    }
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
    assert_eq!(bridge.transferred().sent, 0);
    assert!(!format!("{bridge:?}").contains(bridge.base_url()));
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn websocket_upgrade_stays_on_the_direct_connection() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let url =
        format!("{}/socket", bridge.base_url()).replacen("http:", "ws:", 1);
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        "direct".into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap().to_text().unwrap(),
        "direct"
    );
    bridge.close().await;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .is_ok()
    );
    server.close().await;
}

#[tokio::test]
async fn cancelling_a_response_releases_the_remote_stream() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let mut response = reqwest::get(format!("{}/slow", bridge.base_url()))
        .await
        .unwrap();
    assert!(!response.chunk().await.unwrap().unwrap().is_empty());
    drop(response);
    tokio::time::timeout(Duration::from_secs(3), async {
        while server.state.streams.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled playback kept a remote stream alive");
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn wrong_peer_key_never_receives_an_http_request() {
    let server = Server::start().await;
    let mut descriptor = server.descriptor.clone();
    descriptor.endpoint_key = SecretKey::generate().public().to_string();
    let bridge = Bridge::start(descriptor).await.unwrap();
    let timings = observe_paths(&bridge);
    assert!(
        tokio::time::timeout(Duration::from_secs(15), bridge.connect())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
    assert_eq!(bridge.transferred().sent, 0);
    let result = timings.try_recv().unwrap();
    assert_eq!(result.acquisition, PathAcquisition::Dial);
    assert!(!result.succeeded);
    assert!(timings.try_recv().is_err());
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn a_new_route_wakes_the_host_even_when_it_missed_the_loss() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    bridge.connect().await.unwrap();
    let first = bridge.path_changed(BridgePath::default()).await;
    assert_eq!(first.generation, 1);
    assert!(first.available);
    let client = reqwest::Client::new();
    // A nonce-bearing challenge must come back to the lifecycle for a
    // fresh nonce and clock sample if its route is lost.
    let answer = client
        .get(format!(
            "{}/api/v1/users/me/content-access",
            bridge.base_url()
        ))
        .header("x-ferrex-verification-nonce", "fixture")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 502);
    assert_eq!(answer.headers()["x-ferrex-direct-unavailable"], "1");
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 1);
    bridge.connect().await.unwrap();
    let next = tokio::time::timeout(
        Duration::from_secs(1),
        bridge.path_changed(first),
    )
    .await
    .unwrap();
    assert!(next.available);
    assert_eq!(next.generation, 2);
    // Neither a genuine upstream 502 nor the redirect fence counts as loss.
    for path in ["/peer-502", "/redirect"] {
        let answer = client
            .get(format!("{}{path}", bridge.base_url()))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 502);
        assert!(!answer.headers().contains_key("x-ferrex-direct-unavailable"));
    }
    bridge.close().await;
    assert!(bridge.path_changed(next).await.closed);
    server.close().await;
}

#[tokio::test]
async fn a_slow_session_handler_on_a_responsive_path_does_not_replace_the_socket()
 {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    bridge.connect().await.unwrap();
    let original = server
        .state
        .current
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .stable_id();
    let mut status = bridge.subscribe();
    bridge.network_changed();
    let reply = reqwest::get(format!("{}/api/v1/users/me", bridge.base_url()))
        .await
        .unwrap();
    assert_eq!(reply.text().await.unwrap(), "slow answer");
    assert!(!status.has_changed().unwrap());
    assert_eq!(*status.borrow_and_update(), BridgeStatus::Direct);
    assert_eq!(
        server
            .state
            .current
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .stable_id(),
        original
    );
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn handoff_during_a_stalled_session_read_shares_one_verified_replacement()
{
    let server = Server::start().await;
    let target: SocketAddr = server.descriptor.addresses[0].parse().unwrap();
    let proxy = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut descriptor = server.descriptor.clone();
    descriptor.addresses = vec![proxy.local_addr().unwrap().to_string()];
    let cut = Arc::new(AtomicBool::new(false));
    let blocked = cut.clone();
    let proxy_task = tokio::spawn(async move {
        let mut peer = None;
        let mut bytes = vec![0; 65536];
        loop {
            let (length, from) = proxy.recv_from(&mut bytes).await.unwrap();
            // Simulate a NAT that discarded the binding for an existing
            // session. A fresh QUIC handshake can open a new binding.
            if blocked.load(Ordering::SeqCst) {
                if from == target || length < 1200 || bytes[0] & 0x80 == 0 {
                    continue;
                }
                blocked.store(false, Ordering::SeqCst);
            }
            let to = if from == target {
                peer
            } else {
                peer = Some(from);
                Some(target)
            };
            if let Some(to) = to {
                let _ = proxy.send_to(&bytes[..length], to).await;
            }
        }
    });
    let bridge = Bridge::start(descriptor).await.unwrap();
    let client = reqwest::Client::new();
    let url = format!("{}/api/v1/setup/status", bridge.base_url());
    assert_eq!(client.get(&url).send().await.unwrap().status(), 200);
    let first = bridge.path_changed(BridgePath::default()).await;
    // A short interruption should recover on the original session.
    cut.store(true, Ordering::SeqCst);
    bridge.network_changed();
    let (answer, _) = tokio::join!(client.get(&url).send(), async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        cut.store(false, Ordering::SeqCst);
    });
    assert_eq!(answer.unwrap().status(), 200);
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    cut.store(true, Ordering::SeqCst);
    let start = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(4), async {
        let reads = (0..6).map(|_| client.get(&url).send());
        let (results, _) =
            tokio::join!(futures_util::future::join_all(reads), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                for _ in 0..5 {
                    bridge.network_changed();
                }
            });
        for result in results {
            assert_eq!(result.unwrap().text().await.unwrap(), "ready");
        }
        let next = bridge.path_changed(first).await;
        assert!(next.available);
        assert_eq!(next.generation, 2);
    })
    .await
    .expect("stalled checks waited for QUIC idle timeout");
    println!("handoff to six recovered checks in {:?}", start.elapsed());
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 2);
    bridge.close().await;
    proxy_task.abort();
    server.close().await;
}

#[tokio::test]
async fn losing_the_active_udp_route_stops_delivery_and_allows_a_direct_reconnect()
 {
    let server = Server::start().await;
    let target: SocketAddr = server.descriptor.addresses[0].parse().unwrap();
    let proxy = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let proxy_address = proxy.local_addr().unwrap();
    let forwarding = Arc::new(AtomicBool::new(true));
    let forward = forwarding.clone();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let proxy_task = tokio::spawn(async move {
        let mut peer = None;
        let mut bytes = vec![0; 65536];
        loop {
            let (length, from) = tokio::select! { _ = stop.cancelled() => break, result = proxy.recv_from(&mut bytes) => result.unwrap() };
            let to = if from == target {
                peer
            } else {
                peer = Some(from);
                Some(target)
            };
            if forward.load(Ordering::SeqCst)
                && let Some(to) = to
            {
                let _ = proxy.send_to(&bytes[..length], to).await;
            }
        }
    });
    let mut descriptor = server.descriptor.clone();
    descriptor.addresses = vec![proxy_address.to_string()];
    let bridge = Bridge::start(descriptor).await.unwrap();
    let timings = observe_paths(&bridge);
    // A short disruption should leave a live upgrade on its original session.
    let url =
        format!("{}/socket", bridge.base_url()).replacen("http:", "ws:", 1);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    forwarding.store(false, Ordering::SeqCst);
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            "still here".into(),
        ))
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(350), socket.next())
            .await
            .is_err()
    );
    forwarding.store(true, Ordering::SeqCst);
    let echo = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("brief loss broke the session")
        .unwrap()
        .unwrap();
    assert_eq!(echo.to_text().unwrap(), "still here");
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    drop(socket);
    let mut response = reqwest::get(format!("{}/slow", bridge.base_url()))
        .await
        .unwrap();
    // A warm replacement can use another IP learned from the peer. Hold
    // its identity reply so we cannot miss a sub-millisecond change in status.
    server.state.hold_identity.store(true, Ordering::SeqCst);
    let mut status = bridge.subscribe();
    let cut = std::time::Instant::now();
    forwarding.store(false, Ordering::SeqCst);
    // Include scheduling slack, but catch a regression to the old 13 s.
    tokio::time::timeout(Duration::from_secs(10), async {
        status
            .wait_for(|s| *s == BridgeStatus::Unavailable)
            .await
            .unwrap();
        while let Ok(Some(_)) = response.chunk().await {}
    })
    .await
    .expect("direct path loss did not terminate the connection");
    let detection = cut.elapsed();
    drop(response);
    let stopped = bridge.transferred().received;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(bridge.transferred().received, stopped);
    let restored = std::time::Instant::now();
    forwarding.store(true, Ordering::SeqCst);
    server.state.hold_identity.store(false, Ordering::SeqCst);
    server.state.release.notify_one();
    let response = reqwest::Client::new()
        .get(format!("{}/file", bridge.base_url()))
        .bearer_auth("fixture")
        .header("range", "bytes=4-7")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.text().await.unwrap(), "4567");
    // The WebSocket dial, a reused stream, the automatic replacement and
    // the range request that joined or reused it each record one sample.
    let samples: Vec<_> = timings.try_iter().collect();
    assert!(samples.iter().all(|sample| sample.succeeded));
    use PathAcquisition::{Dial, Redial, Reuse};
    assert_eq!(
        samples.iter().map(|t| t.acquisition).collect::<Vec<_>>(),
        [Dial, Reuse, Redial, Reuse]
    );
    println!(
        "UDP loss detected in {detection:?}, restored to verified range in {:?}",
        restored.elapsed()
    );
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 2);
    bridge.close().await;
    cancel.cancel();
    proxy_task.await.unwrap();
    server.close().await;
}

#[test]
fn descriptor_preserves_identity_and_rejects_proxy_inputs() {
    let mut descriptor = ConnectionDescriptor {
        version: 1,
        server_id: Uuid::new_v4(),
        endpoint_key: SecretKey::generate().public().to_string(),
        addresses: vec!["media.example:33111".into()],
        directory_url: None,
        relay_url: None,
    };
    assert_eq!(
        ConnectionDescriptor::from_link(&descriptor.to_link().unwrap())
            .unwrap(),
        descriptor
    );
    let identity = descriptor.identity_key().unwrap();
    descriptor.addresses = vec!["[2001:db8::1]:33111".into()];
    assert_eq!(descriptor.identity_key().unwrap(), identity);
    for address in [
        "0.0.0.0:2",
        "239.0.0.1:2",
        "127.0.0.1:0",
        "user@media.example:2",
        "media.example:2/path",
        "media.example:2?x=y",
    ] {
        descriptor.addresses = vec![address.into()];
        assert!(descriptor.validate().is_err(), "accepted {address}");
    }
}

#[tokio::test]
async fn direct_ipv6_routes_are_available_to_the_native_bridge() {
    let server = Server::bind("[::1]:0").await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let response = reqwest::Client::new()
        .get(format!("{}/file", bridge.base_url()))
        .bearer_auth("fixture")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "0123456789abcdef");
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn wrong_database_uuid_is_refused_before_credentials_are_forwarded() {
    let server = Server::start().await;
    let mut descriptor = server.descriptor.clone();
    descriptor.server_id = Uuid::new_v4();
    let bridge = Bridge::start(descriptor).await.unwrap();
    let response = reqwest::Client::new()
        .get(format!("{}/file", bridge.base_url()))
        .bearer_auth("fixture")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
    assert_eq!(bridge.status(), BridgeStatus::IdentityMismatch);
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn closing_during_a_dial_is_terminal_and_idempotent() {
    let server = Server::start().await;
    let bridge =
        Arc::new(Bridge::start(server.descriptor.clone()).await.unwrap());
    let connecting = bridge.clone();
    let dial = tokio::spawn(async move {
        let _ = connecting.connect().await;
    });
    tokio::task::yield_now().await;
    bridge.close().await;
    dial.await.unwrap();
    assert_eq!(bridge.status(), BridgeStatus::Closed);
    assert!(bridge.connect().await.is_err());
    bridge.close().await;
    assert_eq!(bridge.status(), BridgeStatus::Closed);
    server.close().await;
}

#[tokio::test]
async fn native_runtime_closes_captured_requests_and_local_proxy_cannot_escape()
{
    let server = Server::start().await;
    let connection =
        ferrex_connect::NativeConnection::start(server.descriptor.clone())
            .unwrap();
    let base = connection.base_url().to_owned();
    let proxy = url::Url::parse(&base)
        .unwrap()
        .origin()
        .ascii_serialization();
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(proxy).unwrap())
        .build()
        .unwrap();
    let response = client
        .get(format!("{base}/file"))
        .bearer_auth("fixture")
        .header("Range", "bytes=4-7")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.text().await.unwrap(), "4567");
    assert_eq!(
        client
            .get("http://unrelated.invalid/file")
            .bearer_auth("fixture")
            .send()
            .await
            .unwrap()
            .status(),
        502
    );
    let mut response = client.get(format!("{base}/slow")).send().await.unwrap();
    assert!(response.chunk().await.unwrap().is_some());
    for _ in 0..8 {
        connection.network_changed();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    connection.connect().await.unwrap();
    assert_eq!(server.state.identities.load(Ordering::SeqCst), 1);
    assert!(response.chunk().await.unwrap().is_some());
    connection.close().await.unwrap();
    connection.network_changed();
    assert_eq!(connection.status(), BridgeStatus::Closed);
    assert!(client.get(format!("{base}/file")).send().await.is_err());
    connection.close().await.unwrap();
    server.close().await;
}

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
    Bridge, BridgeStatus, ConnectionDescriptor, PathAcquisition, PathTiming,
    direct_endpoint,
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use iroh::{Endpoint, SecretKey, TransportAddr};
use tokio::net::UdpSocket;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

#[derive(Clone, Default)]
struct StateData {
    revoked: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    streams: Arc<AtomicUsize>,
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
                get(move || {
                    let identity = identity.clone();
                    async move { axum::Json(identity) }
                }),
            )
            .route("/file", get(file))
            .route(
                "/probe",
                get(|State(state): State<StateData>| async move {
                    state.requests.fetch_add(1, Ordering::SeqCst);
                    "native engine probe"
                }),
            )
            .route(
                "/audio",
                get(|State(state): State<StateData>| async move {
                    state.requests.fetch_add(1, Ordering::SeqCst);
                    let mut wav = b"RIFF".to_vec();
                    wav.extend(1636u32.to_le_bytes());
                    wav.extend(b"WAVEfmt ");
                    wav.extend(16u32.to_le_bytes());
                    wav.extend(1u16.to_le_bytes());
                    wav.extend(1u16.to_le_bytes());
                    wav.extend(8000u32.to_le_bytes());
                    wav.extend(16000u32.to_le_bytes());
                    wav.extend(2u16.to_le_bytes());
                    wav.extend(16u16.to_le_bytes());
                    wav.extend(b"data");
                    wav.extend(1600u32.to_le_bytes());
                    wav.resize(1644, 0);
                    ([("content-type", "audio/wav")], wav)
                }),
            )
            .route("/slow", get(slow))
            .route("/socket", get(socket))
            .with_state(state.clone());
        let cancel = CancellationToken::new();
        let tasks = TaskTracker::new();
        let ep = endpoint.clone();
        let stop = cancel.clone();
        let tracker = tasks.clone();
        tasks.spawn(async move {
            loop {
                let incoming = tokio::select! { biased; _ = stop.cancelled() => break, incoming = ep.accept() => match incoming {Some(i) => i,None => break} };
                let app = app.clone();
                let stop = stop.clone();
                let children = tracker.clone();
                tracker.spawn(async move {
                    let connection = tokio::select! { _ = stop.cancelled() => return, c = incoming => match c {Ok(c) => c,Err(_) => return} };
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
async fn cutting_the_only_udp_route_stops_delivery_and_allows_a_direct_reconnect()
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
    let response = reqwest::get(format!("{}/slow", bridge.base_url()))
        .await
        .unwrap();
    forwarding.store(false, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(20), async {
        while bridge.status() == BridgeStatus::Direct {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("direct path loss did not terminate the connection");
    drop(response);
    let stopped = bridge.transferred().received;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(bridge.transferred().received, stopped);
    forwarding.store(true, Ordering::SeqCst);
    let response = reqwest::Client::new()
        .get(format!("{}/file", bridge.base_url()))
        .bearer_auth("fixture")
        .header("range", "bytes=4-7")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.text().await.unwrap(), "4567");
    let first = timings.try_recv().unwrap();
    let second = timings.try_recv().unwrap();
    assert_eq!(first.acquisition, PathAcquisition::Dial);
    assert_eq!(second.acquisition, PathAcquisition::Redial);
    assert!(first.succeeded && second.succeeded);
    assert!(timings.try_recv().is_err());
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
    connection.close().await.unwrap();
    assert_eq!(connection.status(), BridgeStatus::Closed);
    assert!(client.get(format!("{base}/file")).send().await.is_err());
    connection.close().await.unwrap();
    server.close().await;
}

/// Exercises the real libsoup HTTP engine with an explicit process-local proxy.
#[tokio::test]
#[ignore = "requires gst-launch-1.0 in the queue check environment"]
async fn native_gstreamer_http_reaches_only_the_pinned_bridge() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let proxy = url::Url::parse(bridge.base_url())
        .unwrap()
        .origin()
        .ascii_serialization();
    let output = tokio::process::Command::new("gst-launch-1.0")
        .args([
            "-q",
            "souphttpsrc",
            &format!("location={}/probe", bridge.base_url()),
            &format!("proxy={proxy}"),
            "automatic-redirect=false",
            "!",
            "fakesink",
        ])
        .env("http_proxy", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("no_proxy", "")
        .env("NO_PROXY", "")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(20), output)
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 1);
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
#[ignore = "requires mpv in the queue check environment"]
async fn native_mpv_plays_direct_bytes_with_system_proxy_disabled() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let output = tokio::process::Command::new("mpv")
        .args([
            "--no-config",
            "--vo=null",
            "--ao=null",
            "--terminal=no",
            "--ytdl=no",
            "--stream-lavf-o=http_proxy=",
            &format!("{}/audio", bridge.base_url()),
        ])
        .env("http_proxy", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("no_proxy", "")
        .env("NO_PROXY", "")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(20), output)
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(server.state.requests.load(Ordering::SeqCst) > 0);
    assert!(bridge.transferred().received > 1600);
    bridge.close().await;
    server.close().await;
}

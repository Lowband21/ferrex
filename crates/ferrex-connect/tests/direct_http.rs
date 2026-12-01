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
    Bridge, BridgeStatus, ConnectionDescriptor, direct_endpoint,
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

#[tokio::test]
async fn range_authentication_and_revocation_survive_the_bridge() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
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
    assert!(
        tokio::time::timeout(Duration::from_secs(15), bridge.connect())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);
    assert_eq!(bridge.transferred().sent, 0);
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

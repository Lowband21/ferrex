use std::{
    convert::Infallible,
    fmt, io,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use anyhow::ensure;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode, body::Incoming, header, service::service_fn,
};
use hyper_util::rt::TokioIo;
use iroh::Endpoint;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    sync::{Mutex, Semaphore, watch},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    ALPN, ConnectionDescriptor, client_endpoint,
    route::{DIRECT_PATH_WAIT, DirectRoute, NoDirectPath},
};

mod pool;
mod request;
mod resume;
use pool::RouteState;

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type Body = UnsyncBoxBody<Bytes, BoxError>;

/// Transport state only; a direct connection does not grant content authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeStatus {
    /// A new direct route is being established.
    Connecting,
    /// The pinned peer is connected directly.
    Direct,
    /// No direct connection is available.
    Unavailable,
    /// The relay reached the server, but no direct path formed from this
    /// network, and Ferrex never sends application data through a relay.
    NoDirectRoute,
    /// The encrypted peer did not confirm the pinned database identity.
    IdentityMismatch,
    /// This bridge has permanently closed.
    Closed,
}

/// One bridge's transport history. A replacement can go from Direct back
/// to Direct between reads of the watch channel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BridgePath {
    /// Increases once per newly installed, identity-checked route.
    pub generation: u64,
    /// Transport only. The session must still verify its own authority.
    pub available: bool,
    /// No further changes can arrive.
    pub closed: bool,
}

/// Bytes crossing the direct HTTP streams, including HTTP protocol overhead.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct TransferBytes {
    /// Received HTTP bytes.
    pub received: u64,
    /// Sent HTTP bytes.
    pub sent: u64,
}

/// How the bridge obtained the path for a stream. Reuse can include
/// waiting behind a concurrent dial, but performs no dial of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathAcquisition {
    /// First dial on a bridge, including retries before any path worked.
    Dial,
    /// The bridge found a closed connection and had to dial again.
    Redial,
    /// Used a live connection or joined an attempt already in progress.
    Reuse,
}

/// One monotonic path acquisition. Contains no peer, request or error data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathTiming {
    /// Decision made after acquiring the shared connection lock.
    pub acquisition: PathAcquisition,
    /// Total wait for the path, bounded to ten minutes.
    pub elapsed_ms: u32,
    /// The direct path was available, independent of HTTP authorization.
    pub succeeded: bool,
}

struct PathObserver {
    revision: Box<dyn Fn() -> u64 + Send + Sync>,
    report: Box<dyn Fn(u64, PathTiming) + Send + Sync>,
}

struct Shared {
    endpoint: Endpoint,
    descriptor: ConnectionDescriptor,
    /// The endpoint has a relay transport, so streams need a pinned direct path.
    relayed: bool,
    connection: Mutex<RouteState>,
    path_observer: OnceLock<PathObserver>,
    discovered: Mutex<Option<crate::discovery::SignedAddressRecord>>,
    cancel: CancellationToken,
    network_changed: tokio::sync::Notify,
    tasks: TaskTracker,
    status: watch::Sender<BridgeStatus>,
    generation: AtomicU64,
    handoff: watch::Sender<Option<(u64, Instant)>>,
    checking: Mutex<()>,
    received: AtomicU64,
    sent: AtomicU64,
    authority: String,
    prefix: String,
}

/// An authenticated loopback HTTP facade over a pinned, direct QUIC connection.
///
/// Call `close` when switching accounts or servers. Dropping also cancels work,
/// but explicit close additionally waits for all owned tasks to finish.
pub struct Bridge {
    shared: Arc<Shared>,
    base_url: String,
}

impl fmt::Debug for Bridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bridge")
            .field("server_id", &self.shared.descriptor.server_id)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Bridge {
    /// Start a local facade. Peer authentication occurs before forwarding HTTP.
    pub async fn start(
        descriptor: ConnectionDescriptor,
    ) -> anyhow::Result<Self> {
        descriptor.validate()?;
        let endpoint =
            client_endpoint(crate::descriptor::relay(&descriptor)?).await?;
        Self::with_endpoint(descriptor, endpoint).await
    }

    /// Start a facade from one server to another. The other side knows this
    /// one by `key`, and nobody needs a password. Keep that apart from the key
    /// that this server listens with: a relay takes two endpoints with one key
    /// for the same, and only reaches the newer one.
    pub async fn start_as(
        descriptor: ConnectionDescriptor,
        key: iroh::SecretKey,
    ) -> anyhow::Result<Self> {
        descriptor.validate()?;
        let relay = crate::descriptor::relay(&descriptor)?;
        let endpoint = crate::calling_endpoint(key, relay).await?;
        Self::with_endpoint(descriptor, endpoint).await
    }

    /// Network lab only: use a caller-built endpoint (for a test relay's
    /// certificate). It must have a relay transport exactly when the descriptor
    /// names a relay, or the direct-only rule is not enforced.
    #[cfg(feature = "assisted-direct-prototype")]
    #[doc(hidden)]
    pub async fn with_endpoint_for_lab(
        descriptor: ConnectionDescriptor,
        endpoint: Endpoint,
    ) -> anyhow::Result<Self> {
        descriptor.validate()?;
        Self::with_endpoint(descriptor, endpoint).await
    }

    pub(crate) async fn with_endpoint(
        descriptor: ConnectionDescriptor,
        endpoint: Endpoint,
    ) -> anyhow::Result<Self> {
        let relayed = descriptor.relay_url.is_some();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let local = listener.local_addr()?;
        let secret: [u8; 32] = rand::random();
        let prefix =
            format!("/__ferrex_connect/{}", URL_SAFE_NO_PAD.encode(secret));
        let (status, _) = watch::channel(BridgeStatus::Unavailable);
        let base_url = format!("http://{local}{prefix}");
        let shared = Arc::new(Shared {
            endpoint,
            descriptor,
            relayed,
            connection: Mutex::new(RouteState::Idle),
            path_observer: OnceLock::new(),
            discovered: Mutex::new(None),
            cancel: CancellationToken::new(),
            network_changed: tokio::sync::Notify::new(),
            tasks: TaskTracker::new(),
            status,
            generation: AtomicU64::new(0),
            handoff: watch::channel(None).0,
            checking: Mutex::new(()),
            received: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            authority: local.to_string(),
            prefix,
        });
        let state = shared.clone();
        // A UI or OS callback can run on a thread without a Tokio runtime.
        // Coalesce bursts and leave rechecking interfaces to the endpoint.
        shared.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = state.cancel.cancelled() => {},
                _ = async {
                    loop {
                        state.network_changed.notified().await;
                        state.endpoint.network_change().await;
                    }
                } => {},
            }
        });
        let state = shared.clone();
        shared.tasks.spawn(async move {
            // Match the peer's handler budget. An artwork burst may exceed
            // it. Backpressure new local requests in the listener backlog
            // instead of accepting and resetting their sockets.
            let capacity = Arc::new(Semaphore::new(64));
            loop {
                let permit = tokio::select! {
                    biased;
                    _ = state.cancel.cancelled() => break,
                    permit = capacity.clone().acquire_owned() => match permit {
                        Ok(permit) => permit,
                        Err(_) => break,
                    },
                };
                let socket = tokio::select! {
                    biased;
                    _ = state.cancel.cancelled() => break,
                    result = listener.accept() => match result { Ok((s, _)) => s, Err(_) => break },
                };
                // Separate HTTP pools (e.g. artwork and the player) cannot
                // reuse each other's sockets. Keep the last 16 permits
                // turning over after each response, even under load.
                let keep_alive = capacity.available_permits() >= 16;
                let connection_state = state.clone();
                state.tasks.spawn(async move {
                    let _permit = permit;
                    let cancel = connection_state.cancel.clone();
                    let service = service_fn(move |request| forward(request, connection_state.clone(), keep_alive));
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => {},
                        _ = hyper::server::conn::http1::Builder::new()
                            .timer(hyper_util::rt::TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(30))
                            .max_buf_size(64 * 1024)
                            .serve_connection(TokioIo::new(socket), service).with_upgrades() => {},
                    }
                });
            }
        });
        Ok(Self { shared, base_url })
    }

    /// Secret-bearing local URL for native API and playback clients. Do not log.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Current transport status, independent of the Ferrex login state.
    pub fn status(&self) -> BridgeStatus {
        *self.shared.status.borrow()
    }

    /// Subscribe to connection state changes without polling.
    pub fn subscribe(&self) -> watch::Receiver<BridgeStatus> {
        self.shared.status.subscribe()
    }

    /// Wait for confirmed loss, a newly verified route or shutdown. The
    /// generation and status are sampled under the same watch lock.
    pub async fn path_changed(&self, after: BridgePath) -> BridgePath {
        let mut status = self.subscribe();
        loop {
            let path = {
                let current = status.borrow_and_update();
                BridgePath {
                    generation: self.shared.generation.load(Ordering::Relaxed),
                    available: *current == BridgeStatus::Direct,
                    closed: *current == BridgeStatus::Closed,
                }
            };
            if path.closed || path != after {
                return path;
            }
            status.changed().await.expect("bridge owns sender");
        }
    }

    /// Attach one passive observer before connecting. The recorder can be
    /// cleared without closing the bridge. Read its revision before each
    /// acquisition (zero disables sampling) and return it only for checking
    /// that the same receiver is still installed. Neither callback runs
    /// under the path lock. Both must be synchronous, non-blocking and
    /// must not retain the bridge.
    pub fn observe_paths(
        &self,
        revision: impl Fn() -> u64 + Send + Sync + 'static,
        report: impl Fn(u64, PathTiming) + Send + Sync + 'static,
    ) -> bool {
        let observer = PathObserver {
            revision: Box::new(revision),
            report: Box::new(report),
        };
        self.shared.path_observer.set(observer).is_ok()
    }

    /// Ask iroh to refresh local routes without replacing a healthy stream,
    /// opening a connection, or changing the authenticated peer.
    pub fn network_changed(&self) {
        let current = self.shared.status.borrow();
        if *current == BridgeStatus::Direct {
            self.shared.handoff.send_replace(Some((
                self.shared.generation.load(Ordering::Relaxed),
                Instant::now(),
            )));
        }
        self.shared.network_changed.notify_one();
    }

    /// Snapshot direct stream transfer counters.
    pub fn transferred(&self) -> TransferBytes {
        TransferBytes {
            received: self.shared.received.load(Ordering::Relaxed),
            sent: self.shared.sent.load(Ordering::Relaxed),
        }
    }

    /// Establish the pinned direct route, without sending an application request.
    pub async fn connect(&self) -> anyhow::Result<()> {
        self.shared.connection().await.map(|_| ())
    }

    /// Cancel requests and upgrades, close QUIC, and join all owned tasks.
    pub async fn close(&self) {
        self.cancel();
        self.shared.endpoint.close().await;
        self.shared.tasks.close();
        self.shared.tasks.wait().await;
    }

    /// Synchronously revoke this bridge before awaiting its shutdown.
    pub fn cancel(&self) {
        self.shared.cancel.cancel();
        self.shared.set_status(BridgeStatus::Closed);
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
        self.shared.set_status(BridgeStatus::Closed);
    }
}

/// The pinned endpoint answered with another server identity or protocol.
#[derive(Debug, thiserror::Error)]
#[error(
    "The server identity does not match this connection. Import a fresh link from its owner."
)]
pub struct IdentityMismatch;

// A shutting-down QUIC listener can refuse incoming handshakes until its
// socket is released. An application close or a refusal during peer
// verification is a different result and must not take this path.
fn listener_refused(error: &anyhow::Error) -> bool {
    use iroh::endpoint::{
        ConnectError, ConnectingError, ConnectionError, TransportErrorCode,
    };
    let source = match error.downcast_ref::<ConnectError>() {
        Some(ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        })
        | Some(ConnectError::Connection { source, .. }) => source,
        _ => return false,
    };
    matches!(source, ConnectionError::ConnectionClosed(close)
        if close.error_code == TransportErrorCode::CONNECTION_REFUSED)
}

impl Shared {
    // Closed is terminal even when a dial completion races teardown on another
    // worker. Serialize the check and publication through the watch sender.
    fn set_status(&self, status: BridgeStatus) {
        self.status.send_if_modified(|current| {
            if *current == BridgeStatus::Closed {
                return false;
            }
            if status == BridgeStatus::Direct {
                self.generation.fetch_add(1, Ordering::Relaxed);
            } else if *current == status {
                return false;
            }
            *current = status;
            true
        });
    }

    async fn verify_identity(
        self: &Arc<Self>,
        route: &DirectRoute,
    ) -> anyhow::Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Identity {
            version: u32,
            server_id: uuid::Uuid,
            endpoint_key: String,
        }
        let (send, recv) = route.open_bi().await?;
        let io = Metered {
            inner: tokio::io::join(recv, send),
            state: self.clone(),
        };
        let (mut sender, http) =
            hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        let stop = self.cancel.clone();
        self.tasks.spawn(async move {
            tokio::select! {biased; _ = stop.cancelled() => {}, _ = http => {} }
        });
        let request = Request::builder()
            .uri("/.well-known/ferrex-connect")
            .header(header::HOST, "ferrex")
            .header(header::CONNECTION, "close")
            .body(Full::new(Bytes::new()))?;
        let response = sender.send_request(request).await?;
        if response.status() != StatusCode::OK {
            return Err(IdentityMismatch.into());
        }
        let body = http_body_util::Limited::new(response.into_body(), 4096)
            .collect()
            .await
            .map_err(|error| {
                // A cut inside the HTTP body is not evidence that the
                // owner changed the server identity.
                if error.is::<http_body_util::LengthLimitError>() {
                    anyhow::Error::new(IdentityMismatch)
                } else {
                    anyhow::anyhow!("interrupted identity response")
                }
            })?
            .to_bytes();
        let identity: Identity =
            serde_json::from_slice(&body).map_err(|_| IdentityMismatch)?;
        if identity.version != 1
            || identity.server_id != self.descriptor.server_id
            || identity.endpoint_key.parse::<iroh::EndpointId>().ok()
                != Some(route.connection().remote_id())
        {
            return Err(IdentityMismatch.into());
        }
        Ok(())
    }

    // Sample before locking, and call the native recorder only after releasing
    // the lock. A background replacement has its own timing even if the next
    // request only needs to wait for the tail of that attempt.
    fn measure_path(&self) -> impl FnOnce(PathAcquisition, bool) + '_ {
        let timing = self.path_observer.get().and_then(|observer| {
            let revision = (observer.revision)();
            (revision != 0).then(|| (observer, revision, Instant::now()))
        });
        move |acquisition, succeeded| {
            if let Some((observer, revision, start)) = timing
                && !self.cancel.is_cancelled()
            {
                let timing = PathTiming {
                    acquisition,
                    elapsed_ms: start.elapsed().as_millis().min(600_000) as u32,
                    succeeded,
                };
                (observer.report)(revision, timing);
            }
        }
    }

    async fn connection(self: &Arc<Self>) -> anyhow::Result<DirectRoute> {
        ensure!(!self.cancel.is_cancelled(), "connection closed");
        let finish = self.measure_path();
        let mut acquisition = PathAcquisition::Reuse;
        let result = self.acquire(&mut acquisition).await;
        finish(acquisition, result.is_ok());
        result
    }

    async fn dial(
        self: &Arc<Self>,
        descriptor: &ConnectionDescriptor,
        retry_refusal: &AtomicBool,
    ) -> anyhow::Result<DirectRoute> {
        crate::descriptor::connect(&self.descriptor, descriptor, |address| {
            self.dial_address(address, retry_refusal)
        })
        .await
    }

    async fn dial_address(
        self: &Arc<Self>,
        address: iroh::EndpointAddr,
        retry_refusal: &AtomicBool,
    ) -> anyhow::Result<DirectRoute> {
        match self.try_address(address.clone()).await {
            Ok(Some(route)) => return Ok(route),
            Err(error)
                if listener_refused(&error)
                    && retry_refusal.swap(false, Ordering::Relaxed) =>
            {
                // Give the old listener time to let go of its port. Spread
                // reconnects after a server restart across the same deadline.
                let delay = rand::random_range(125..=250);
                tracing::debug!(
                    delay_ms = delay,
                    "direct replacement temporarily refused"
                );
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            Err(error) => return Err(error),
            Ok(None) => tracing::debug!(
                "direct identity exchange interrupted, reconnecting"
            ),
        }
        // A path can disappear between the QUIC handshake and the first
        // response. Retry only this credential-free exchange, at most once
        // per candidate and inside the original deadline. No HTTP request
        // from the caller has been dispatched yet.
        self.try_address(address).await?.ok_or_else(|| {
            anyhow::anyhow!("direct verification interrupted again")
        })
    }

    /// None means a direct route formed but the identity exchange was
    /// interrupted. A returned identity refusal always stops the dial.
    async fn try_address(
        self: &Arc<Self>,
        address: iroh::EndpointAddr,
    ) -> anyhow::Result<Option<DirectRoute>> {
        let began = tokio::time::Instant::now();
        let connection = self.endpoint.connect(address, ALPN).await?;
        let connected = tokio::time::Instant::now();
        // A faster candidate, timeout or caller cancellation can drop this
        // future partway through path selection or the identity exchange.
        let mut pending = PendingConnection(Some(connection.clone()));
        let route =
            DirectRoute::establish(connection, self.relayed, DIRECT_PATH_WAIT)
                .await?;
        let direct = tokio::time::Instant::now();
        // Identity is the first application request, so it is pinned too.
        // A relay can keep QUIC open after the IP path disappears, even
        // before the verified route has an observer in the pool.
        tokio::select! {
            biased;
            result = self.verify_identity(&route) => match result {
                Err(error) if error.is::<IdentityMismatch>() => return Err(error),
                Err(_) => return Ok(None),
                Ok(()) if !route.is_open() => return Ok(None),
                Ok(()) => {}
            },
            _ = route.close_when_path_lost() => return Ok(None),
        }
        pending.0 = None;
        tracing::debug!(
            quic_ms = (connected - began).as_millis() as u64,
            path_ms = (direct - connected).as_millis() as u64,
            identity_ms = direct.elapsed().as_millis() as u64,
            "direct peer verified"
        );
        Ok(Some(route))
    }
}

struct PendingConnection(Option<iroh::endpoint::Connection>);

impl Drop for PendingConnection {
    fn drop(&mut self) {
        if let Some(connection) = &self.0 {
            connection.close(1u32.into(), b"direct dial abandoned");
        }
    }
}

// Only the loopback facade can mark a failure to reach the peer. A peer's
// own HTTP 502 (or a refused redirect) is still an HTTP answer.
const TRANSPORT_HEADER: &str = "x-ferrex-direct-unavailable";

#[derive(Debug, thiserror::Error)]
#[error("direct request interrupted")]
struct TransportFailure;

async fn forward(
    mut request: Request<Incoming>,
    state: Arc<Shared>,
    keep_alive: bool,
) -> Result<Response<Body>, Infallible> {
    let result = async {
        ensure!(!request.headers().contains_key(header::ORIGIN), "browser request refused");
        ensure!(request.headers().get(header::HOST).and_then(|h| h.to_str().ok()) == Some(&state.authority), "invalid bridge authority");
        // Native media engines may explicitly use this same loopback socket as
        // their HTTP proxy to override system proxy discovery. Only our own
        // authority is accepted; this never becomes an arbitrary proxy.
        ensure!(request.method() != hyper::Method::CONNECT, "proxy request refused");
        if let Some(scheme) = request.uri().scheme_str() {
            ensure!(scheme == "http" && request.uri().authority().is_some_and(|a| a.as_str() == state.authority), "proxy destination refused");
        }
        let raw = request.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/");
        let path = raw.strip_prefix(&state.prefix).filter(|p| p.starts_with('/')).ok_or_else(|| anyhow::anyhow!("invalid bridge credential"))?;
        *request.uri_mut() = path.parse()?;
        // The authenticated transport provides this context; request headers do not.
        for name in ["forwarded", "x-forwarded-for", "x-forwarded-proto", "x-forwarded-host"] {
            request.headers_mut().remove(name);
        }
        request.headers_mut().insert(header::HOST, hyper::header::HeaderValue::from_static("ferrex"));
        let client_upgrade = hyper::upgrade::on(&mut request);
        let mut read = request::Read::capture(&request);
        let (route, mut response) = state.send(request, &mut read).await
            .map_err(|_| anyhow::Error::new(TransportFailure))?;
        response.headers_mut().remove(TRANSPORT_HEADER);
        if response.status() == StatusCode::SWITCHING_PROTOCOLS {
            let peer_upgrade = hyper::upgrade::on(&mut response);
            let cancel = state.cancel.clone();
            state.tasks.spawn(async move {
                let transfer = async {
                    let (client, peer) = tokio::try_join!(client_upgrade, peer_upgrade)?;
                    let mut client = TokioIo::new(client);
                    let mut peer = TokioIo::new(peer);
                    tokio::io::copy_bidirectional(&mut client, &mut peer).await?;
                    Ok::<_, anyhow::Error>(())
                };
                tokio::select! { _ = cancel.cancelled() => {}, _ = transfer => {} }
            });
        }
        // Redirects must not take a session or media request outside the pinned peer.
        if response.status().is_redirection() && response.headers().contains_key(header::LOCATION) {
            anyhow::bail!("redirect outside the direct transport refused");
        }
        Ok::<_, anyhow::Error>(resume::response(state, route, response, read))
    }.await;
    let mut response = result.unwrap_or_else(|error| {
        let mut reply = Response::builder().status(StatusCode::BAD_GATEWAY);
        if error.is::<TransportFailure>() {
            reply = reply.header(TRANSPORT_HEADER, "1");
        }
        reply
            .body(
                Full::new(Bytes::from_static(
                    b"Ferrex direct connection unavailable",
                ))
                .map_err(|never| -> BoxError { match never {} })
                .boxed_unsync(),
            )
            .unwrap()
    });
    // Disabling keep-alive on the whole connection would change the
    // Connection header on a 101 response and break the WebSocket handshake.
    if !keep_alive && response.status() != StatusCode::SWITCHING_PROTOCOLS {
        response.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
    }
    Ok(response)
}

struct Metered<T> {
    inner: T,
    state: Arc<Shared>,
}

impl<T: AsyncRead + Unpin> AsyncRead for Metered<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buffer);
        self.state.received.fetch_add(
            (buffer.filled().len() - before) as u64,
            Ordering::Relaxed,
        );
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buffer);
        if let Poll::Ready(Ok(count)) = result {
            self.state.sent.fetch_add(count as u64, Ordering::Relaxed);
        }
        result
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

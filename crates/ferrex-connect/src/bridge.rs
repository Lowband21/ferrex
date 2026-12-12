use std::{
    convert::Infallible,
    fmt, io,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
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
    /// An existing direct connection was still open.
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
    connection: Mutex<Option<DirectRoute>>,
    path_observer: OnceLock<PathObserver>,
    discovered: Mutex<Option<crate::discovery::SignedAddressRecord>>,
    cancel: CancellationToken,
    tasks: TaskTracker,
    status: watch::Sender<BridgeStatus>,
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
            connection: Mutex::new(None),
            path_observer: OnceLock::new(),
            discovered: Mutex::new(None),
            cancel: CancellationToken::new(),
            tasks: TaskTracker::new(),
            status,
            received: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            authority: local.to_string(),
            prefix,
        });
        let state = shared.clone();
        shared.tasks.spawn(async move {
            let capacity = Arc::new(Semaphore::new(64));
            loop {
                let socket = tokio::select! {
                    biased;
                    _ = state.cancel.cancelled() => break,
                    result = listener.accept() => match result { Ok((s, _)) => s, Err(_) => break },
                };
                let Ok(permit) = capacity.clone().try_acquire_owned() else { continue; };
                let connection_state = state.clone();
                state.tasks.spawn(async move {
                    let _permit = permit;
                    let cancel = connection_state.cancel.clone();
                    let service = service_fn(move |request| forward(request, connection_state.clone()));
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => {},
                        _ = hyper::server::conn::http1::Builder::new()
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

impl Shared {
    // Closed is terminal even when a dial completion races teardown on another
    // worker. Serialize the check and publication through the watch sender.
    fn set_status(&self, status: BridgeStatus) {
        self.status.send_if_modified(|current| {
            if *current == BridgeStatus::Closed || *current == status {
                false
            } else {
                *current = status;
                true
            }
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
            .map_err(|_| IdentityMismatch)?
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
    async fn connection(self: &Arc<Self>) -> anyhow::Result<DirectRoute> {
        ensure!(!self.cancel.is_cancelled(), "connection closed");
        let timing = self.path_observer.get().and_then(|observer| {
            let revision = (observer.revision)();
            (revision != 0).then(|| (observer, revision, Instant::now()))
        });
        let mut acquisition = PathAcquisition::Reuse;
        let result = self.acquire(&mut acquisition).await;
        if let Some((observer, revision, start)) = timing
            && !self.cancel.is_cancelled()
        {
            let timing = PathTiming {
                acquisition,
                elapsed_ms: start.elapsed().as_millis().min(600_000) as u32,
                succeeded: result.is_ok(),
            };
            (observer.report)(revision, timing);
        }
        result
    }

    async fn acquire(
        self: &Arc<Self>,
        acquisition: &mut PathAcquisition,
    ) -> anyhow::Result<DirectRoute> {
        let mut current = self.connection.lock().await;
        ensure!(!self.cancel.is_cancelled(), "connection closed");
        if let Some(route) = current
            .as_ref()
            .filter(|r| r.connection().close_reason().is_none())
        {
            return Ok(route.clone());
        }
        *acquisition = if current.is_some() {
            PathAcquisition::Redial
        } else {
            PathAcquisition::Dial
        };
        self.set_status(BridgeStatus::Connecting);
        let attempt = async {
            let mut discovered = self.discovered.lock().await;
            crate::discovery::connect_with_discovery(
                &self.descriptor,
                &mut discovered,
                |descriptor| async move { self.dial(&descriptor).await },
                || async {
                    crate::discovery::DirectoryClient::new(
                        self.descriptor.directory_url.as_deref().ok_or_else(
                            || anyhow::anyhow!("directory not configured"),
                        )?,
                    )?
                    .lookup(&self.descriptor.endpoint_key)
                    .await
                },
            )
            .await
        };
        let result = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(anyhow::anyhow!("connection closed")),
            result = tokio::time::timeout(Duration::from_secs(12), attempt) =>
                result.map_err(|_| anyhow::anyhow!("direct connection timed out")).and_then(|r| r),
        };
        match result {
            Ok(route) => {
                ensure!(!self.cancel.is_cancelled(), "connection closed");
                self.set_status(BridgeStatus::Direct);
                *current = Some(route.clone());
                let state = self.clone();
                let observed = route.clone();
                self.tasks.spawn(async move {
                    tokio::select! {
                        biased;
                        _ = state.cancel.cancelled() => {},
                        // Also closes a relayed connection whose direct path died.
                        _ = observed.close_when_path_lost() => {
                            // Do not let a retired connection overwrite a newer route's state.
                            let current = state.connection.lock().await;
                            let id = observed.connection().stable_id();
                            if current.as_ref().is_some_and(|c| c.connection().stable_id() == id) {
                                state.set_status(BridgeStatus::Unavailable);
                            }
                        },
                    }
                });
                Ok(route)
            }
            Err(error) => {
                self.set_status(if self.cancel.is_cancelled() {
                    BridgeStatus::Closed
                } else if error.is::<IdentityMismatch>() {
                    BridgeStatus::IdentityMismatch
                } else if error.is::<NoDirectPath>() {
                    BridgeStatus::NoDirectRoute
                } else {
                    BridgeStatus::Unavailable
                });
                Err(error)
            }
        }
    }

    async fn dial(
        self: &Arc<Self>,
        descriptor: &ConnectionDescriptor,
    ) -> anyhow::Result<DirectRoute> {
        let address = crate::descriptor::resolve(descriptor).await?;
        let connection = self.endpoint.connect(address, ALPN).await?;
        let route = match DirectRoute::establish(
            connection.clone(),
            self.relayed,
            DIRECT_PATH_WAIT,
        )
        .await
        {
            Ok(route) => route,
            Err(error) => {
                connection.close(1u32.into(), b"no direct path");
                return Err(error);
            }
        };
        // Identity is the first application request, so it is pinned too.
        if let Err(error) = self.verify_identity(&route).await {
            connection.close(1u32.into(), b"identity verification failed");
            return Err(error);
        }
        Ok(route)
    }
}

async fn forward(
    mut request: Request<Incoming>,
    state: Arc<Shared>,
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
        let route = state.connection().await?;
        let (send, recv) = route.open_bi().await?;
        let io = Metered { inner: tokio::io::join(recv, send), state: state.clone() };
        let (mut sender, http) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        let cancel = state.cancel.clone();
        state.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {},
                _ = http.with_upgrades() => {},
            }
        });
        let mut response = sender.send_request(request).await?;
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
        Ok::<_, anyhow::Error>(response.map(|body| body.map_err(|e| -> BoxError { Box::new(e) }).boxed_unsync()))
    }.await;
    Ok(result.unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(
                Full::new(Bytes::from_static(
                    b"Ferrex direct connection unavailable",
                ))
                .map_err(|never| -> BoxError { match never {} })
                .boxed_unsync(),
            )
            .unwrap()
    }))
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

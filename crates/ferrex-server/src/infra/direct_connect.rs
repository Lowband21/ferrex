//! HTTP ingress over the direct-only Ferrex transport. An optional relay helps
//! clients find a direct path; ferrex_connect::route keeps every response off it.
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::Context as _;

use axum::{
    Router,
    extract::{ConnectInfo, Request},
    http::StatusCode,
    middleware::{Next, from_fn},
};
use ferrex_connect::{
    ConnectionDescriptor, DirectRoute, Endpoint, RelayUrl, SecretKey,
    TransportAddr, direct_endpoint,
    route::{DIRECT_PATH_WAIT, server_config},
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use tokio::sync::Semaphore;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

/// Connections at once: of everybody, and of one device or server. A device
/// that changes its network leaves a few behind for a while.
const CONNECTIONS: usize = 256;
const OF_ONE: usize = 16;

/// How many connections each of them has, by its key.
#[derive(Clone, Default)]
struct Guests(Arc<Mutex<HashMap<String, usize>>>);

/// The place of one connection.
struct Guest(Guests, String);

impl Guests {
    /// `None` if this one has so many already that others would find no place.
    fn enter(&self, who: String) -> Option<Guest> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = all.entry(who.clone()).or_default();
        if *count >= OF_ONE {
            return None;
        }
        *count += 1;
        drop(all);
        Some(Guest(self.clone(), who))
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let all = &self.0.0;
        let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = all.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                all.remove(&self.1);
            }
        }
    }
}

/// Trusted peer context supplied by the encrypted acceptor, never by headers.
#[derive(Clone, Debug)]
pub struct DirectPeer {
    pub endpoint_key: String,
}

/// Owns the direct listener and all of its connection/stream tasks.
#[derive(Debug)]
pub struct DirectListener {
    endpoint: Endpoint,
    server_id: Uuid,
    relay: Option<RelayUrl>,
    cancel: CancellationToken,
    tasks: TaskTracker,
    mapping: tokio::sync::watch::Receiver<super::direct_status::GatewayMapping>,
}

impl DirectListener {
    /// Start direct ingress around the existing initialized application router.
    /// The caller supplies a router configured for encrypted termination here.
    pub async fn bind(
        key: SecretKey,
        bind: SocketAddr,
        map_port: bool,
        relay: Option<RelayUrl>,
        router: Router,
        server_id: Uuid,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !server_id.is_nil(),
            "missing persistent server identity"
        );
        // Lease ownership is explicit below; avoid a second mapper inside Iroh.
        let relayed = relay.is_some();
        let endpoint = direct_endpoint(key, bind, false, relay.clone()).await?;
        // With a relay, migration stays off so a path cannot move onto it.
        let accept_config = server_config(&endpoint, relayed);
        let identity = serde_json::json!({"version":1,"server_id":server_id,"endpoint_key":endpoint.id().to_string()});
        // Available only after the pinned encrypted handshake. Clients verify
        // this database binding before forwarding credentials or trusting caches.
        let router = router.route(
            "/.well-known/ferrex-connect",
            axum::routing::get(move || {
                let identity = identity.clone();
                async move { axum::Json(identity) }
            }),
        );
        let cancel = CancellationToken::new();
        let tasks = TaskTracker::new();
        let (mapping_status, mapping) = tokio::sync::watch::channel(
            super::direct_status::GatewayMapping::Disabled,
        );
        if map_port {
            if let Some(port) = endpoint
                .bound_sockets()
                .iter()
                .find(|address| address.is_ipv4())
                .and_then(|address| std::num::NonZeroU16::new(address.port()))
            {
                mapping_status.send_replace(
                    super::direct_status::GatewayMapping::Requested,
                );
                let mapper = portmapper::Client::default();
                mapper.update_local_port(port);
                tasks.spawn(super::direct_status::mapping_loop(
                    endpoint.clone(),
                    mapper,
                    mapping_status,
                    cancel.clone(),
                ));
            } else {
                mapping_status.send_replace(
                    super::direct_status::GatewayMapping::Unavailable,
                );
            }
        }
        let listen = endpoint.clone();
        let stop = cancel.clone();
        let children = tasks.clone();
        tasks.spawn(async move {
            let capacity = Arc::new(Semaphore::new(CONNECTIONS));
            let guests = Guests::default();
            loop {
                let incoming = tokio::select! { biased; _ = stop.cancelled() => break, incoming = listen.accept() => match incoming {Some(i) => i,None => break} };
                let Ok(permit) = capacity.clone().try_acquire_owned() else {incoming.refuse(); continue;};
                let router = router.clone();
                let stop = stop.clone();
                let streams = children.clone();
                let accept_config = accept_config.clone();
                let guests = guests.clone();
                children.spawn(async move {
                    let _permit = permit;
                    let accepting = async { anyhow::Ok(incoming.accept_with(accept_config)?.await?) };
                    let connection = tokio::select! { biased; _ = stop.cancelled() => return, connection = accepting => match connection {Ok(c) => c,Err(_) => return} };
                    let Some(_guest) = guests.enter(connection.remote_id().to_string()) else { connection.close(2u32.into(), b"too many connections"); return; };
                    // No stream is accepted, and so no response written, before a direct path exists.
                    let route = tokio::select! { biased; _ = stop.cancelled() => return, route = DirectRoute::establish(connection.clone(), relayed, DIRECT_PATH_WAIT) => match route {
                        Ok(route) => route,
                        Err(error) => { tracing::debug!(%error, "direct connection refused"); connection.close(1u32.into(), b"no direct path"); return; }
                    } };
                    let peer = DirectPeer { endpoint_key: connection.remote_id().to_string() };
                    let Some(address) = route.remote_ip() else { return; };
                    let watched = route.clone();
                    let watch_stop = stop.clone();
                    streams.spawn(async move {
                        tokio::select! { biased; _ = watch_stop.cancelled() => {}, _ = watched.close_when_path_lost() => {} }
                    });
                    let app = router.layer(from_fn(remote_request))
                        .layer(axum::Extension(peer))
                        .layer(axum::Extension(ConnectInfo(address)));
                    let stream_capacity = Arc::new(Semaphore::new(64));
                    loop {
                        // Leave requests queued in QUIC when all handlers are
                        // busy. Accepting and immediately dropping the stream
                        // resets a healthy client's next request, even a user
                        // action that the bridge must never replay.
                        let permit = tokio::select! {
                            biased;
                            _ = stop.cancelled() => break,
                            _ = connection.closed() => break,
                            permit = stream_capacity.clone().acquire_owned() => match permit {
                                Ok(permit) => permit,
                                Err(_) => break,
                            },
                        };
                        let stream = tokio::select! {biased; _ = stop.cancelled() => break, stream = route.accept_bi() => match stream {Ok(s) => s,Err(_) => break} };
                        let app = app.clone();
                        let stop = stop.clone();
                        streams.spawn(async move {
                            let _permit = permit;
                            tokio::select! {
                                biased;
                                _ = stop.cancelled() => {},
                                result = hyper::server::conn::http1::Builder::new()
                                    .timer(hyper_util::rt::TokioTimer::new())
                                    .header_read_timeout(std::time::Duration::from_secs(30))
                                    .max_buf_size(64 * 1024)
                                    .serve_connection(TokioIo::new(tokio::io::join(stream.1, stream.0)), TowerToHyperService::new(app))
                                    .with_upgrades() => { if let Err(error) = result {tracing::debug!(%error, "direct HTTP stream closed");} },
                            }
                        });
                    }
                });
            }
        });
        Ok(Self {
            endpoint,
            server_id,
            relay,
            cancel,
            tasks,
            mapping,
        })
    }

    /// Export direct address hints; callers replace these with configured public
    /// addresses when the socket is behind NAT. This does not claim reachability.
    pub fn descriptor(&self) -> ConnectionDescriptor {
        ConnectionDescriptor::new(
            self.server_id,
            self.endpoint.id().to_string(),
            self.endpoint
                .addr()
                .addrs
                .iter()
                .filter_map(|a| match a {
                    TransportAddr::Ip(ip) => Some(ip.to_string()),
                    _ => None,
                })
                .take(8)
                .collect(),
            None,
            self.relay.as_ref().map(ToString::to_string),
        )
    }

    pub async fn close(&self) {
        self.cancel.cancel();
        self.endpoint.close().await;
        self.tasks.close();
        self.tasks.wait().await;
    }
}

impl Drop for DirectListener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn remote_request(
    mut request: Request,
    next: Next,
) -> Result<axum::response::Response, StatusCode> {
    // Existing clients need the setup status probe, but remote ingress is never
    // a route for taking over initial server setup.
    let path = request.uri().path();
    if path.starts_with("/api/v1/setup/")
        && path != ferrex_core::api::routes::v1::setup::STATUS
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.extensions().get::<DirectPeer>().is_none() {
        return Err(StatusCode::FORBIDDEN);
    }
    for name in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-proto",
        "x-forwarded-host",
    ] {
        request.headers_mut().remove(name);
    }
    Ok(next.run(request).await)
}

/// Start only when explicitly enabled. The disabled path touches no identity file
/// and opens no UDP socket or router mapping. Without the right identity it
/// stays off, because saved servers would refuse another one.
pub async fn start(
    state: &crate::infra::app_state::AppState,
) -> anyhow::Result<Option<DirectListener>> {
    let config = &state.config().direct;
    if !config.enabled {
        return Ok(None);
    }
    let server_id = sqlx::query_scalar!(
        "SELECT server_id FROM content_access_server WHERE singleton=true"
    )
    .fetch_one(state.postgres().pool())
    .await?;
    let path = &config.key_file;
    let home = state.settings_store().home();
    let key =
        crate::infra::direct_identity::load_or_create(path, home, server_id);
    let key = match key {
        Ok(key) => key,
        // A new database that got nothing back has another identity. People
        // at home still need the server, and its operator needs to see why.
        Err(error) => {
            tracing::error!("direct remote access stays off. {error:#}");
            return Ok(None);
        }
    };
    let relay = config
        .relay_url
        .as_deref()
        .map(str::parse::<RelayUrl>)
        .transpose()
        .context("invalid FERREX_DIRECT_RELAY_URL")?;
    if !config.advertised_addresses.is_empty() || relay.is_some() {
        configured_descriptor(config, server_id, key.public().to_string())?
            .validate()?;
    }
    let listener = DirectListener::bind(
        key.clone(),
        config.bind,
        config.map_port,
        relay,
        crate::infra::http_app::create_app(state.clone(), true),
        server_id,
    )
    .await?;
    listener
        .tasks
        .spawn(crate::infra::direct_status::report_loop(
            listener.endpoint.clone(),
            server_id,
            config.bind,
            path.clone(),
            listener.mapping.clone(),
            listener.cancel.clone(),
        ));
    if config.publish {
        crate::infra::direct_publication::start(
            config.clone(),
            server_id,
            key,
            listener.endpoint.clone(),
            listener.mapping.clone(),
            listener.cancel.clone(),
            &listener.tasks,
        );
    }
    tracing::info!(address = %config.bind, server_id = %server_id, mapping_requested = config.map_port, relay = config.relay_url.as_deref().unwrap_or("none"), "direct remote listener started; external reachability unverified");
    Ok(Some(listener))
}

pub fn configured_descriptor(
    config: &ferrexctl::models::direct::DirectConfig,
    server_id: Uuid,
    endpoint_key: String,
) -> anyhow::Result<ConnectionDescriptor> {
    let mut addresses = config.advertised_addresses.clone();
    if addresses.is_empty()
        && let Some(report) =
            super::direct_status::read_report(&config.key_file)?
        && report.matches(
            config,
            server_id,
            &endpoint_key,
            ferrex_connect::discovery::unix_now()?,
        )
    {
        addresses = report.public_candidates;
    }
    // With a relay, a link may name no address: clients hole-punch instead.
    anyhow::ensure!(
        !addresses.is_empty() || config.relay_url.is_some(),
        "set FERREX_DIRECT_ADDRESSES to reachable host:port candidates, set FERREX_DIRECT_RELAY_URL, or wait for a reported public gateway mapping, before sharing"
    );
    let descriptor = ConnectionDescriptor::new(
        server_id,
        endpoint_key,
        addresses,
        config.directory_url.clone(),
        config.relay_url.clone(),
    );
    descriptor.validate()?;
    Ok(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{task::JoinSet, time::timeout};

    #[tokio::test]
    async fn direct_burst_waits_for_a_handler_without_resetting_a_request()
    -> anyhow::Result<()> {
        // Hold all workers on a single real QUIC connection, then enqueue
        // more requests. The bound still applies while the burst drains.
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let ready = entered.clone();
        let hold = release.clone();
        let router = Router::new().route(
            "/busy",
            axum::routing::post(move || {
                let ready = ready.clone();
                let hold = hold.clone();
                async move {
                    ready.add_permits(1);
                    let _permit = hold.acquire().await.unwrap();
                    "stored"
                }
            }),
        );
        let bind = "127.0.0.1:0".parse()?;
        let listener = DirectListener::bind(
            SecretKey::generate(),
            bind,
            false,
            None,
            router,
            Uuid::new_v4(),
        )
        .await?;
        let client =
            direct_endpoint(SecretKey::generate(), bind, false, None).await?;
        let connection = client
            .connect(listener.endpoint.addr(), ferrex_connect::ALPN)
            .await?;
        let mut requests = JoinSet::new();
        for _ in 0..80 {
            let connection = connection.clone();
            requests.spawn(async move {
                let (mut send, mut recv) = connection.open_bi().await?;
                send.write_all(b"POST /busy HTTP/1.1\r\nHost: ferrex\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
                let response = recv.read_to_end(2048).await?;
                anyhow::Ok(response)
            });
        }
        let deadline = Duration::from_secs(8);
        timeout(deadline, entered.acquire_many(64)).await??.forget();
        assert!(
            timeout(Duration::from_millis(100), requests.join_next())
                .await
                .is_err(),
            "a queued request was reset while all handlers were busy"
        );
        assert_eq!(
            entered.available_permits(),
            0,
            "handler bound was bypassed"
        );
        release.add_permits(64);
        timeout(deadline, async {
            while let Some(result) = requests.join_next().await {
                let response = result??;
                assert!(response.starts_with(b"HTTP/1.1 200 OK"));
                assert!(response.ends_with(b"stored"));
            }
            anyhow::Ok(())
        })
        .await??;
        assert_eq!(
            entered.available_permits(),
            16,
            "each POST ran exactly once"
        );
        connection.close(0u32.into(), b"done");
        client.close().await;
        listener.close().await;
        Ok(())
    }
}

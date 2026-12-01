//! HTTP ingress over the relay-disabled Ferrex transport.
use std::{net::SocketAddr, sync::Arc};

use axum::{
    Router,
    extract::{ConnectInfo, Request},
    http::StatusCode,
    middleware::{Next, from_fn},
};
use ferrex_connect::{
    ConnectionDescriptor, Endpoint, SecretKey, TransportAddr, direct_endpoint,
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use tokio::sync::Semaphore;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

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
    cancel: CancellationToken,
    tasks: TaskTracker,
}

impl DirectListener {
    /// Start direct ingress around the existing initialized application router.
    /// The caller supplies a router configured for encrypted termination here.
    pub async fn bind(
        key: SecretKey,
        bind: SocketAddr,
        map_port: bool,
        router: Router,
        server_id: Uuid,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !server_id.is_nil(),
            "missing persistent server identity"
        );
        let endpoint = direct_endpoint(key, bind, map_port).await?;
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
        let listen = endpoint.clone();
        let stop = cancel.clone();
        let children = tasks.clone();
        tasks.spawn(async move {
            let capacity = Arc::new(Semaphore::new(64));
            loop {
                let incoming = tokio::select! { biased; _ = stop.cancelled() => break, incoming = listen.accept() => match incoming {Some(i) => i,None => break} };
                let Ok(permit) = capacity.clone().try_acquire_owned() else {incoming.refuse(); continue;};
                let router = router.clone();
                let stop = stop.clone();
                let streams = children.clone();
                children.spawn(async move {
                    let _permit = permit;
                    let connection = tokio::select! { biased; _ = stop.cancelled() => return, connection = incoming => match connection {Ok(c) => c,Err(_) => return} };
                    let peer = DirectPeer { endpoint_key: connection.remote_id().to_string() };
                    let Some(address) = connection.paths().iter().find_map(|p| match p.remote_addr() {TransportAddr::Ip(addr) => Some(*addr), _ => None}) else { return; };
                    let app = router.layer(from_fn(remote_request))
                        .layer(axum::Extension(peer))
                        .layer(axum::Extension(ConnectInfo(address)));
                    let stream_capacity = Arc::new(Semaphore::new(64));
                    loop {
                        let stream = tokio::select! {biased; _ = stop.cancelled() => break, stream = connection.accept_bi() => match stream {Ok(s) => s,Err(_) => break} };
                        let Ok(permit) = stream_capacity.clone().try_acquire_owned() else { drop(stream); continue; };
                        let app = app.clone();
                        let stop = stop.clone();
                        streams.spawn(async move {
                            let _permit = permit;
                            tokio::select! {
                                biased;
                                _ = stop.cancelled() => {},
                                result = hyper::server::conn::http1::Builder::new()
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
            cancel,
            tasks,
        })
    }

    /// Export direct address hints; callers replace these with configured public
    /// addresses when the socket is behind NAT. This does not claim reachability.
    pub fn descriptor(&self) -> ConnectionDescriptor {
        ConnectionDescriptor {
            version: 1,
            server_id: self.server_id,
            endpoint_key: self.endpoint.id().to_string(),
            addresses: self
                .endpoint
                .addr()
                .addrs
                .iter()
                .filter_map(|a| match a {
                    TransportAddr::Ip(ip) => Some(ip.to_string()),
                    _ => None,
                })
                .take(8)
                .collect(),
            directory_url: None,
        }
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
/// and opens no UDP socket or router mapping.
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
    let path = config
        .key_file
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("direct key path is required"))?;
    let key = crate::infra::direct_identity::load_or_create(path, server_id)?;
    if !config.advertised_addresses.is_empty() {
        configured_descriptor(config, server_id, key.public().to_string())?
            .validate()?;
    }
    let listener = DirectListener::bind(
        key.clone(),
        config.bind,
        config.map_port,
        crate::infra::http_app::create_app(state.clone(), true),
        server_id,
    )
    .await?;
    if config.publish {
        crate::infra::direct_publication::start(
            config.clone(),
            server_id,
            key,
            listener.cancel.clone(),
            &listener.tasks,
        );
    }
    tracing::info!(address = %config.bind, server_id = %server_id, mapping_requested = config.map_port, "direct remote listener started; external reachability unverified");
    Ok(Some(listener))
}

pub fn configured_descriptor(
    config: &ferrexctl::models::direct::DirectConfig,
    server_id: Uuid,
    endpoint_key: String,
) -> anyhow::Result<ConnectionDescriptor> {
    anyhow::ensure!(
        !config.advertised_addresses.is_empty(),
        "set FERREX_DIRECT_ADDRESSES to reachable host:port candidates before sharing a connection"
    );
    let descriptor = ConnectionDescriptor {
        version: 1,
        server_id,
        endpoint_key,
        addresses: config.advertised_addresses.clone(),
        directory_url: config.directory_url.clone(),
    };
    descriptor.validate()?;
    Ok(descriptor)
}

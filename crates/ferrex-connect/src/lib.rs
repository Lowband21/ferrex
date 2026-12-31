//! Direct-only encrypted transport shared by Ferrex hosts.
//!
//! Every endpoint starts from Iroh's crypto-only preset, without implicit address
//! lookup. A relay is optional and owner-configured. It helps the two ends find a
//! direct UDP path, but Ferrex application data never crosses it: see [`route`].
//! Without a relay, a failed direct route simply fails.

use std::{net::SocketAddr, time::Duration};

use iroh::endpoint::{
    BindOpts, Builder, PortmapperConfig, QuicTransportConfig, RelayMode,
    presets,
};

mod bridge;
mod descriptor;
pub mod discovery;
pub mod local_resource;
mod native;
pub mod persistence;
pub mod route;
pub mod tv_setup;
pub use native::NativeConnection;

pub use bridge::{
    Bridge, BridgePath, BridgeStatus, IdentityMismatch, PathAcquisition,
    PathTiming, TransferBytes,
};
pub use ferrex_model::connection::{ConnectionDescriptor, ServerProfile};
pub use iroh::{
    Endpoint, EndpointId, RelayUrl, SecretKey, TransportAddr,
    endpoint::Connection,
};
pub use route::{DirectRoute, NoDirectPath};

/// Ferrex HTTP/1 byte streams, including HTTP upgrades, over QUIC.
pub const ALPN: &[u8] = b"ferrex/http/1";

/// Construct a server endpoint without third-party address lookup. Router
/// mapping is explicitly opt-in even when the library default enables it. A
/// relay, when given, only helps clients find a direct path to this endpoint.
pub async fn direct_endpoint(
    key: SecretKey,
    bind: SocketAddr,
    map_port: bool,
    relay: Option<RelayUrl>,
) -> anyhow::Result<Endpoint> {
    Ok(direct_builder(key, map_port, relay)?
        .bind_addr(bind)?
        .bind()
        .await?)
}

pub(crate) async fn client_endpoint(
    relay: Option<RelayUrl>,
) -> anyhow::Result<Endpoint> {
    calling_endpoint(SecretKey::generate(), relay).await
}

/// An endpoint that only calls others, and that they know by its key.
pub(crate) async fn calling_endpoint(
    key: SecretKey,
    relay: Option<RelayUrl>,
) -> anyhow::Result<Endpoint> {
    Ok(direct_builder(key, false, relay)?
        .bind_addr("0.0.0.0:0")?
        .bind_addr_with_opts(
            "[::]:0",
            BindOpts::default().set_is_required(false),
        )?
        .bind()
        .await?)
}

fn direct_builder(
    key: SecretKey,
    map_port: bool,
    relay: Option<RelayUrl>,
) -> anyhow::Result<Builder> {
    configured_builder(key, map_port, relay.map(Into::into), |config| config)
}

/// Exercise the production path selector and timeouts in the private relay lab.
#[doc(hidden)]
#[cfg(feature = "assisted-direct-prototype")]
pub fn assisted_builder_for_lab(
    key: SecretKey,
    relay: iroh::RelayMap,
    qlog: std::sync::Arc<dyn iroh::endpoint::QlogFactory>,
) -> anyhow::Result<Builder> {
    configured_builder(key, false, Some(relay), |config| {
        config.qlog_factory(qlog)
    })
}

fn configured_builder(
    key: SecretKey,
    map_port: bool,
    relay: Option<iroh::RelayMap>,
    customize: impl FnOnce(
        iroh::endpoint::QuicTransportConfigBuilder,
    ) -> iroh::endpoint::QuicTransportConfigBuilder,
) -> anyhow::Result<Builder> {
    let mut endpoint = Endpoint::builder(presets::Minimal);
    // QUIC restarts the idle timer on the first ack-eliciting send after
    // receiving a packet. Budget for that keepalive as well as three lost
    // heartbeat intervals. A live relay must not hide loss of the IP path.
    const HEARTBEAT: Duration = Duration::from_millis(1_500);
    const IDLE: Duration = Duration::from_secs(5);
    let transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(IDLE.try_into()?))
        .keep_alive_interval(HEARTBEAT)
        .default_path_keep_alive_interval(HEARTBEAT)
        .default_path_max_idle_timeout(IDLE);
    if relay.is_some() {
        endpoint =
            endpoint.path_selector(std::sync::Arc::new(route::KeepDirect));
    }
    Ok(endpoint
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(match relay {
            Some(map) => RelayMode::Custom(map),
            None => RelayMode::Disabled,
        })
        .clear_address_lookup()
        .clear_ip_transports()
        .transport_config(customize(transport).build())
        .portmapper_config(if map_port {
            PortmapperConfig::default()
        } else {
            PortmapperConfig::Disabled
        }))
}

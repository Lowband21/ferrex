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
mod native;
pub mod persistence;
pub mod route;
pub mod tv_setup;
pub use native::NativeConnection;

pub use bridge::{
    Bridge, BridgeStatus, IdentityMismatch, PathAcquisition, PathTiming,
    TransferBytes,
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
    Ok(direct_builder(SecretKey::generate(), false, relay)?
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
    let mut transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(Duration::from_secs(10).try_into()?))
        .keep_alive_interval(Duration::from_secs(3));
    if relay.is_some() {
        // The relay keeps a connection alive after its direct path dies, so the
        // path's own timeout decides how soon a lost route turns into a redial.
        transport = transport
            .default_path_keep_alive_interval(Duration::from_secs(2))
            .default_path_max_idle_timeout(Duration::from_secs(6));
    }
    Ok(Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(match relay {
            Some(url) => RelayMode::Custom(url.into()),
            None => RelayMode::Disabled,
        })
        .clear_address_lookup()
        .clear_ip_transports()
        .transport_config(transport.build())
        .portmapper_config(if map_port {
            PortmapperConfig::default()
        } else {
            PortmapperConfig::Disabled
        }))
}

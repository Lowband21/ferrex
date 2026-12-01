//! Direct-only encrypted transport shared by Ferrex hosts.
//!
//! Every endpoint starts from Iroh's crypto-only preset. Relays and implicit address
//! lookup are absent, so a failed direct route cannot become a media relay.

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
pub use native::NativeConnection;

pub use bridge::{Bridge, BridgeStatus, IdentityMismatch, TransferBytes};
pub use ferrex_model::connection::{ConnectionDescriptor, ServerProfile};
pub use iroh::{
    Endpoint, EndpointId, SecretKey, TransportAddr, endpoint::Connection,
};

/// Ferrex HTTP/1 byte streams, including HTTP upgrades, over QUIC.
pub const ALPN: &[u8] = b"ferrex/http/1";

/// Construct an endpoint without relay or third-party address lookup transports.
/// Router mapping is explicitly opt-in even when the library default enables it.
pub async fn direct_endpoint(
    key: SecretKey,
    bind: SocketAddr,
    map_port: bool,
) -> anyhow::Result<Endpoint> {
    Ok(direct_builder(key, map_port)?
        .bind_addr(bind)?
        .bind()
        .await?)
}

pub(crate) async fn client_endpoint() -> anyhow::Result<Endpoint> {
    Ok(direct_builder(SecretKey::generate(), false)?
        .bind_addr("0.0.0.0:0")?
        .bind_addr_with_opts(
            "[::]:0",
            BindOpts::default().set_is_required(false),
        )?
        .bind()
        .await?)
}

fn direct_builder(key: SecretKey, map_port: bool) -> anyhow::Result<Builder> {
    Ok(Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .clear_address_lookup()
        .clear_ip_transports()
        .transport_config(
            QuicTransportConfig::builder()
                .max_idle_timeout(Some(Duration::from_secs(10).try_into()?))
                .keep_alive_interval(Duration::from_secs(3))
                .build(),
        )
        .portmapper_config(if map_port {
            PortmapperConfig::default()
        } else {
            PortmapperConfig::Disabled
        }))
}

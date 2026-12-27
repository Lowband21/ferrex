//! Keeps every Ferrex application stream on a direct path when a relay is present.
//!
//! A relay may carry QUIC handshake and NAT traversal control, never Ferrex
//! application data. When the local endpoint has a relay, a connection is used
//! only after Iroh selects a direct IP path. Every send half is then pinned to
//! that path before its first byte. Noq keeps queued and retransmitted data on
//! the pinned path, and the server accepts these connections with passive
//! migration disabled, so the path cannot change class underneath a stream.
//! When the pinned path closes, the connection closes. A bridge that was in
//! use immediately prepares one authenticated replacement.
//!
//! Without a relay, the endpoint has no relay transport, so this module adds no
//! restriction and connections behave as they did before relays existed.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, ensure};
use iroh::endpoint::transports::{
    PathSelection, PathSelectionContext, PathSelector,
};
use iroh::{
    Endpoint, TransportAddr,
    endpoint::{Connection, PathId, RecvStream, SendStream, ServerConfig},
};
use noq::StreamAffinity;

/// With a relay, each application stream is permanently pinned to an IP path.
/// Iroh closes redundant IP paths on the client, so selecting another IP for
/// a small RTT improvement would retire the pin and disconnect every stream.
/// Prefer a live direct path over the relay immediately, then keep that path
/// until it goes away. Ignore paths that closed during selection.
#[derive(Debug)]
pub(crate) struct KeepDirect;

impl PathSelector for KeepDirect {
    fn select(&self, ctx: &PathSelectionContext<'_>) -> PathSelection {
        let mut selected = PathSelection::none();
        let best = ctx
            .paths()
            .filter_map(|path| {
                let address = path.network_path();
                let key = (
                    !address.is_ip(),
                    Some(address) != ctx.current(),
                    path.stats()?.rtt,
                );
                Some((key, path))
            })
            .min_by_key(|(key, _)| *key);
        if let Some((_, path)) = best {
            selected.set(&path);
        }
        selected
    }
}

/// How long a relay-assisted connection may take to find a direct path.
pub const DIRECT_PATH_WAIT: Duration = Duration::from_secs(8);

/// No direct path formed before the deadline; the relay alone is never used.
#[derive(Debug, thiserror::Error)]
#[error(
    "No direct route to the server formed. This network may block direct connections"
)]
pub struct NoDirectPath;

/// A connection whose application streams are restricted to one direct path.
#[derive(Clone, Debug)]
pub struct DirectRoute {
    connection: Connection,
    /// `None` only when the local endpoint has no relay transport.
    path: Option<PathId>,
}

impl DirectRoute {
    /// Waits for a direct path when `relayed` says the local endpoint has a relay.
    /// Without one, the connection must already be direct.
    pub async fn establish(
        connection: Connection,
        relayed: bool,
        wait: Duration,
    ) -> anyhow::Result<Self> {
        if !relayed {
            ensure!(
                connection.paths().iter().all(|path| !path.is_relay()),
                "unexpected relay transport"
            );
            return Ok(Self {
                connection,
                path: None,
            });
        }
        let path = {
            let mut paths = connection.paths_stream();
            let direct = tokio::time::timeout(
                wait,
                paths.wait_any(|path| path.is_ip() && path.is_selected()),
            )
            .await
            .map_err(|_| NoDirectPath)?;
            // The server has the same deadline. Its explicit refusal can
            // arrive just before our timer and must mean the same thing.
            if direct.is_none()
                && matches!(
                    connection.close_reason(),
                    Some(iroh::endpoint::ConnectionError::ApplicationClosed(close))
                        if close.error_code == 1u32.into()
                            && close.reason.as_ref() == b"no direct path"
                )
            {
                return Err(NoDirectPath.into());
            }
            direct
                .context("connection closed before a direct path formed")?
                .id()
        };
        Ok(Self {
            connection,
            path: Some(path),
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Check the pin as well as the connection. A relay can keep the latter
    /// open between path loss and the observer closing the connection.
    pub(crate) fn is_open(&self) -> bool {
        self.connection.close_reason().is_none()
            && self.path.is_none_or(|id| {
                self.connection
                    .paths()
                    .get(id)
                    .is_some_and(|path| path.is_ip())
            })
    }

    /// Include acknowledgements as well as response data. When pinned,
    /// activity on a relay or a different path is no evidence of progress.
    pub(crate) fn direct_bytes_received(&self) -> u64 {
        let paths = self.connection.paths();
        match self.path {
            Some(id) => {
                paths.get(id).map_or(0, |path| path.stats().udp_rx.bytes)
            }
            None => paths
                .iter()
                .filter(|path| path.is_ip())
                .map(|path| path.stats().udp_rx.bytes)
                .sum(),
        }
    }

    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        self.connection.stable_id() == other.connection.stable_id()
    }

    /// The peer's socket address on the direct path, for rate limiting and logs.
    pub fn remote_ip(&self) -> Option<SocketAddr> {
        let paths = self.connection.paths();
        let ip = |path: iroh::endpoint::Path<'_>| match path.remote_addr() {
            TransportAddr::Ip(address) => Some(*address),
            _ => None,
        };
        match self.path {
            Some(id) => paths.get(id).and_then(ip),
            None => paths.iter().find_map(ip),
        }
    }

    /// Opens a stream whose send half cannot leave the direct path.
    pub async fn open_bi(&self) -> anyhow::Result<(SendStream, RecvStream)> {
        let (send, recv) = self.connection.open_bi().await?;
        self.pin(&send)?;
        Ok((send, recv))
    }

    /// Accepts a stream whose send half cannot leave the direct path.
    pub async fn accept_bi(&self) -> anyhow::Result<(SendStream, RecvStream)> {
        let (send, recv) = self.connection.accept_bi().await?;
        self.pin(&send)?;
        Ok((send, recv))
    }

    // Must run before any write, finish or handoff of the send half.
    fn pin(&self, send: &SendStream) -> anyhow::Result<()> {
        if let Some(path) = self.path {
            send.set_affinity(StreamAffinity::Sticky(path))?;
        }
        Ok(())
    }

    /// Closes the connection once its pinned direct path closes. Pinned streams
    /// would otherwise stall while the relay keeps the connection alive.
    /// Returns when the connection closes for any reason.
    pub async fn close_when_path_lost(&self) {
        let Some(path) = self.path else {
            self.connection.closed().await;
            return;
        };
        let lost = {
            let mut paths = self.connection.paths_stream();
            paths.wait_closed(path).await.is_some()
        };
        if lost {
            self.connection.close(2u32.into(), b"direct path lost");
        }
    }
}

/// Accept settings for incoming Ferrex connections. With a relay, passive
/// migration is disabled so an established path cannot move onto the relay.
pub fn server_config(endpoint: &Endpoint, relayed: bool) -> Arc<ServerConfig> {
    Arc::new(
        endpoint
            .create_server_config_builder(vec![crate::ALPN.to_vec()])
            .set_migration(!relayed)
            .build(),
    )
}

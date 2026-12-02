//! Keeps every Ferrex application stream on a direct path when a relay is present.
//!
//! A relay may carry QUIC handshake and NAT traversal control, never Ferrex
//! application data. When the local endpoint has a relay, a connection is used
//! only after Iroh selects a direct IP path. Every send half is then pinned to
//! that path before its first byte. Noq keeps queued and retransmitted data on
//! the pinned path, and the server accepts these connections with passive
//! migration disabled, so the path cannot change class underneath a stream.
//! When the pinned path closes, the whole connection closes and the next request
//! establishes a new one.
//!
//! Without a relay, the endpoint has no relay transport, so this module adds no
//! restriction and connections behave as they did before relays existed.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, ensure};
use iroh::{
    Endpoint, TransportAddr,
    endpoint::{Connection, PathId, RecvStream, SendStream, ServerConfig},
};
use noq::StreamAffinity;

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
            tokio::time::timeout(
                wait,
                paths.wait_any(|path| path.is_ip() && path.is_selected()),
            )
            .await
            .map_err(|_| NoDirectPath)?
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

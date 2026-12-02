//! Narrow native bindings. Networking stays in ferrex-connect, independently
//! of the pure presentation core and of the host's coroutine executor.
use ferrex_connect::{BridgeStatus, NativeConnection, ServerProfile};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ConnectError {
    #[error("{detail}")]
    InvalidProfile { detail: String },
    #[error("Could not start direct access on this device")]
    RuntimeUnavailable,
    #[error(
        "A direct connection is unavailable. Check the server address and UDP access"
    )]
    Unavailable,
    #[error(
        "The server identity changed. Import a fresh connection from its owner"
    )]
    IdentityMismatch,
    #[error("This connection is closed")]
    Closed,
    #[error(
        "No direct route to the server from this network. Try another network, or ask the server owner about a port forward"
    )]
    NoDirectRoute,
    #[error(
        "Could not look up that connection. Check the code link or ask the owner for a new one"
    )]
    CodeUnavailable,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ConnectionProfile {
    /// Persist this public descriptor or URL, never base_url from a handle.
    pub saved_endpoint: String,
    /// Stable account/cache scope, independent of addresses and bridge ports.
    pub identity: String,
    pub server_id: Option<String>,
    pub direct: bool,
}

#[uniffi::export]
pub fn connection_profile(
    input: String,
) -> Result<ConnectionProfile, ConnectError> {
    let profile = ServerProfile::parse(&input).map_err(invalid_profile)?;
    Ok(ConnectionProfile {
        saved_endpoint: profile.saved_endpoint().map_err(invalid_profile)?,
        identity: profile.identity_key().map_err(invalid_profile)?,
        server_id: profile.expected_server_id().map(|id| id.to_string()),
        direct: matches!(profile, ServerProfile::Direct { .. }),
    })
}

#[uniffi::export]
pub fn connection_identity(input: String) -> Result<String, ConnectError> {
    ferrex_model::connection::normalize_identity(&input)
        .map_err(invalid_profile)
}

#[uniffi::export]
pub fn is_directory_connection_link(input: String) -> bool {
    ferrex_connect::discovery::is_directory_connection_link(&input)
}

/// Discovery grants no credentials and must complete before a chooser commits.
#[uniffi::export]
pub async fn resolve_connection_link(
    input: String,
) -> Result<ConnectionProfile, ConnectError> {
    let descriptor = NativeConnection::resolve_link(input)
        .await
        .map_err(|_| ConnectError::CodeUnavailable)?;
    connection_profile(descriptor.to_link().map_err(invalid_profile)?)
}

fn invalid_profile(error: impl std::fmt::Display) -> ConnectError {
    ConnectError::InvalidProfile {
        detail: error.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectConnectionStatus {
    Connecting,
    Direct,
    Unavailable,
    NoDirectRoute,
    IdentityMismatch,
    Closed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DirectTransfer {
    pub received: u64,
    pub sent: u64,
}

#[derive(Debug, uniffi::Object)]
pub struct DirectConnection(NativeConnection);

#[uniffi::export]
impl DirectConnection {
    /// Binds local sockets only; the first request dials on the owned runtime.
    #[uniffi::constructor]
    pub fn new(input: String) -> Result<Self, ConnectError> {
        let ServerProfile::Direct { descriptor } =
            ServerProfile::parse(&input).map_err(invalid_profile)?
        else {
            return Err(invalid_profile(
                "A direct connection link is required",
            ));
        };
        NativeConnection::start(descriptor)
            .map(Self)
            .map_err(|_| ConnectError::RuntimeUnavailable)
    }

    /// Secret process-local route. Do not persist, share or log this string.
    pub fn base_url(&self) -> String {
        self.0.base_url().to_owned()
    }

    pub fn status(&self) -> DirectConnectionStatus {
        match self.0.status() {
            BridgeStatus::Connecting => DirectConnectionStatus::Connecting,
            BridgeStatus::Direct => DirectConnectionStatus::Direct,
            BridgeStatus::Unavailable => DirectConnectionStatus::Unavailable,
            BridgeStatus::NoDirectRoute => {
                DirectConnectionStatus::NoDirectRoute
            }
            BridgeStatus::IdentityMismatch => {
                DirectConnectionStatus::IdentityMismatch
            }
            BridgeStatus::Closed => DirectConnectionStatus::Closed,
        }
    }

    pub fn transferred(&self) -> DirectTransfer {
        let bytes = self.0.transferred();
        DirectTransfer {
            received: bytes.received,
            sent: bytes.sent,
        }
    }

    pub async fn connect(&self) -> Result<(), ConnectError> {
        self.0.connect().await.map_err(|_| match self.0.status() {
            BridgeStatus::IdentityMismatch => ConnectError::IdentityMismatch,
            BridgeStatus::NoDirectRoute => ConnectError::NoDirectRoute,
            BridgeStatus::Closed => ConnectError::Closed,
            _ => ConnectError::Unavailable,
        })
    }

    /// Revoke captured HTTP requests synchronously before changing authority.
    pub fn stop(&self) {
        drop(self.0.close());
    }

    /// Revoke and join all tasks. Safe to call after stop or more than once.
    pub async fn shutdown(&self) {
        let _ = self.0.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn foreign_handle_recreation_keeps_identity_and_revokes_the_old_route()
     {
        let descriptor = ferrex_connect::ConnectionDescriptor {
            version: 1,
            server_id: uuid::Uuid::new_v4(),
            endpoint_key: "11".repeat(32),
            addresses: vec!["127.0.0.1:9".into()],
            directory_url: None,
            relay_url: None,
        };
        let link = descriptor.to_link().unwrap();
        let profile = connection_profile(link.clone()).unwrap();
        let first = DirectConnection::new(link.clone()).unwrap();
        first.stop();
        assert_eq!(first.status(), DirectConnectionStatus::Closed);
        assert!(matches!(first.connect().await, Err(ConnectError::Closed)));
        first.shutdown().await;
        first.shutdown().await;
        let second = DirectConnection::new(link).unwrap();
        assert_ne!(first.base_url(), second.base_url());
        assert_eq!(profile.identity, descriptor.identity_key().unwrap());
        assert!(!profile.saved_endpoint.contains("__ferrex_connect"));
        second.shutdown().await;
    }
}

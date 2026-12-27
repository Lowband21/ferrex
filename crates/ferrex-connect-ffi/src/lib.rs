//! Narrow native bindings. Networking stays in ferrex-connect, independently
//! of the pure presentation core and of the host's coroutine executor.
//! Response decoding rides here too (ferrex-client-core, see `client_core`):
//! this library already carries chrono, which presentation-ffi bans.
use std::sync::Arc;

mod client_core;
mod pin;
pub use client_core::{CatalogIndexHandle, HomeHandle, SeriesWatchHandle};

use ferrex_connect::{
    BridgePath, BridgeStatus, NativeConnection, PathAcquisition, ServerProfile,
    tv_setup::{
        self, SetupError, SetupListener, SetupRequest, SetupSession,
        SetupUpdate, on_runtime,
    },
};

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

/// Changes to the installed route, independent of session authority.
#[derive(Clone, Copy, Debug, uniffi::Record)]
pub struct DirectPathState {
    /// Number of identity-checked routes installed on this bridge.
    pub generation: u64,
    /// Whether a verified direct route is installed.
    pub available: bool,
    /// True once the bridge is permanently retired.
    pub closed: bool,
}

/// What the bridge did when asked for a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectPathUse {
    /// Made an initial connection attempt.
    Dial,
    /// Replaced a closed connection.
    Redial,
    /// Used an open connection.
    Reuse,
}

/// Called from an arbitrary worker. The host must return promptly and must
/// never hold the connection. No URLs, errors or transfer details cross here.
#[uniffi::export(callback_interface)]
pub trait DirectPathObserver: Send + Sync {
    /// The in-memory receiver revision before the wait. Zero skips it.
    /// Only compare this value for cancellation. Never record or export it.
    fn recording_revision(&self) -> u64;

    /// The wait includes contention for the shared path.
    fn observed(
        &self,
        revision: u64,
        usage: DirectPathUse,
        millis: u32,
        succeeded: bool,
    );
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

    /// Wait for the current bridge to change or close, without polling.
    pub async fn path_changed(
        &self,
        after: DirectPathState,
    ) -> DirectPathState {
        let path = self
            .0
            .path_changed(BridgePath {
                generation: after.generation,
                available: after.available,
                closed: after.closed,
            })
            .await;
        DirectPathState {
            generation: path.generation,
            available: path.available,
            closed: path.closed,
        }
    }

    /// Install once, before connect. No callback when the bridge is closed.
    pub fn observe_paths(&self, observer: Box<dyn DirectPathObserver>) -> bool {
        let observer: Arc<dyn DirectPathObserver> = observer.into();
        let begin = observer.clone();
        self.0.observe_paths(
            move || begin.recording_revision(),
            move |revision, timing| {
                let usage = match timing.acquisition {
                    PathAcquisition::Dial => DirectPathUse::Dial,
                    PathAcquisition::Redial => DirectPathUse::Redial,
                    PathAcquisition::Reuse => DirectPathUse::Reuse,
                };
                observer.observed(
                    revision,
                    usage,
                    timing.elapsed_ms,
                    timing.succeeded,
                );
            },
        )
    }

    pub fn transferred(&self) -> DirectTransfer {
        let bytes = self.0.transferred();
        DirectTransfer {
            received: bytes.received,
            sent: bytes.sent,
        }
    }

    pub async fn connect(&self) -> Result<(), ConnectError> {
        self.0.connect().await.map_err(|error| {
            // A new caller can start another dial before a waiter wakes. Only
            // terminal closure applies across attempts.
            if self.0.status() == BridgeStatus::Closed {
                ConnectError::Closed
            } else if error.is::<ferrex_connect::IdentityMismatch>() {
                ConnectError::IdentityMismatch
            } else if error.is::<ferrex_connect::NoDirectPath>() {
                ConnectError::NoDirectRoute
            } else {
                ConnectError::Unavailable
            }
        })
    }

    /// Refresh network interfaces on the existing endpoint. Safe on a UI thread.
    pub fn network_changed(&self) {
        self.0.network_changed();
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

/// Setting up a TV from a phone on the same network (see `ferrex_connect::tv_setup`).
/// Flat, so hosts receive each message as the exception text they show.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum TvSetupError {
    #[error("This is not a Ferrex TV setup code")]
    InvalidInvite,
    #[error("This server address can't be sent to a TV")]
    InvalidLink,
    #[error("This TV has no local network address. Connect it to your network")]
    NoLocalNetwork,
    #[error("This setup code expired")]
    Expired,
    #[error(
        "Couldn't reach the TV. Put this phone on the same Wi-Fi network as the TV"
    )]
    Unreachable,
    #[error("The setup was interrupted")]
    Interrupted,
    #[error("Could not start TV setup on this device")]
    RuntimeUnavailable,
}

impl From<SetupError> for TvSetupError {
    fn from(error: SetupError) -> Self {
        match error {
            SetupError::InvalidInvite => Self::InvalidInvite,
            SetupError::InvalidLink => Self::InvalidLink,
            SetupError::NoLocalNetwork => Self::NoLocalNetwork,
            SetupError::Expired => Self::Expired,
            SetupError::Unreachable => Self::Unreachable,
            SetupError::Interrupted => Self::Interrupted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TvSetupUpdate {
    Connecting,
    SignIn { authorize: String },
    SignedIn,
    Failed { message: String },
}

impl From<SetupUpdate> for TvSetupUpdate {
    fn from(update: SetupUpdate) -> Self {
        match update {
            SetupUpdate::Connecting => Self::Connecting,
            SetupUpdate::SignIn { authorize } => Self::SignIn { authorize },
            SetupUpdate::SignedIn => Self::SignedIn,
            SetupUpdate::Failed { message } => Self::Failed { message },
        }
    }
}

impl From<TvSetupUpdate> for SetupUpdate {
    fn from(update: TvSetupUpdate) -> Self {
        match update {
            TvSetupUpdate::Connecting => Self::Connecting,
            TvSetupUpdate::SignIn { authorize } => Self::SignIn { authorize },
            TvSetupUpdate::SignedIn => Self::SignedIn,
            TvSetupUpdate::Failed { message } => Self::Failed { message },
        }
    }
}

#[uniffi::export]
pub fn is_tv_setup_link(input: String) -> bool {
    tv_setup::is_invite_link(&input)
}

/// Validate a scanned invite offline before asking to share a server.
/// Keep the prefix-only classifier for hosts that route on it.
#[uniffi::export]
pub fn valid_tv_setup_link(input: String) -> bool {
    input == input.trim() && tv_setup::SetupInvite::from_link(&input).is_ok()
}

/// TV: listen on the local network and show [`TvSetupListener::invite`] as a QR code.
#[uniffi::export]
pub async fn start_tv_setup() -> Result<Arc<TvSetupListener>, TvSetupError> {
    let listener = on_runtime(SetupListener::start())
        .await
        .ok_or(TvSetupError::RuntimeUnavailable)??;
    let invite = listener
        .invite()
        .to_link()
        .map_err(|_| TvSetupError::NoLocalNetwork)?;
    Ok(Arc::new(TvSetupListener {
        listener: Arc::new(listener),
        invite,
    }))
}

#[derive(Debug, uniffi::Object)]
pub struct TvSetupListener {
    listener: Arc<SetupListener>,
    invite: String,
}

#[uniffi::export]
impl TvSetupListener {
    /// The QR payload. It names no server and grants nothing by itself.
    pub fn invite(&self) -> String {
        self.invite.clone()
    }

    /// Waits for a phone that scanned this invite. `Expired` means show a new one.
    pub async fn next_request(
        &self,
    ) -> Result<Arc<TvSetupRequest>, TvSetupError> {
        let listener = self.listener.clone();
        let request = on_runtime(async move { listener.next_request().await })
            .await
            .ok_or(TvSetupError::RuntimeUnavailable)??;
        Ok(Arc::new(TvSetupRequest(Arc::new(request))))
    }

    /// Stops accepting phones; a request already handed over keeps working.
    pub fn stop(&self) {
        self.listener.stop();
    }
}

#[derive(Debug, uniffi::Object)]
pub struct TvSetupRequest(Arc<SetupRequest>);

#[uniffi::export]
impl TvSetupRequest {
    /// The phone's server link, already checked like chooser input.
    pub fn link(&self) -> String {
        self.0.link().to_owned()
    }

    /// Tells the phone how setup is going. Any update but `Connecting` ends it.
    pub async fn report(
        &self,
        update: TvSetupUpdate,
    ) -> Result<(), TvSetupError> {
        let request = self.0.clone();
        on_runtime(async move { request.report(update.into()).await })
            .await
            .ok_or(TvSetupError::RuntimeUnavailable)?
            .map_err(|_| TvSetupError::Interrupted)
    }
}

/// Phone: send this phone's server link to the TV that shows `invite`.
#[uniffi::export]
pub async fn send_tv_setup(
    invite: String,
    link: String,
) -> Result<Arc<PhoneTvSetup>, TvSetupError> {
    let session =
        on_runtime(async move { SetupSession::send(&invite, &link).await })
            .await
            .ok_or(TvSetupError::RuntimeUnavailable)??;
    Ok(Arc::new(PhoneTvSetup(Arc::new(session))))
}

#[derive(Debug, uniffi::Object)]
pub struct PhoneTvSetup(Arc<SetupSession>);

#[uniffi::export]
impl PhoneTvSetup {
    /// The TV's next update; `None` after its final one.
    pub async fn next_update(
        &self,
    ) -> Result<Option<TvSetupUpdate>, TvSetupError> {
        let session = self.0.clone();
        Ok(on_runtime(async move { session.next_update().await })
            .await
            .ok_or(TvSetupError::RuntimeUnavailable)??
            .map(Into::into))
    }

    /// Ends the session early. Safe to call more than once.
    pub fn cancel(&self) {
        self.0.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_validation_requires_a_whole_invite() {
        let invite = tv_setup::SetupInvite {
            version: 1,
            endpoint_key: format!("58{}", "66".repeat(31)),
            secret: "01".repeat(16),
            addresses: vec!["127.0.0.1:1234".parse().unwrap()],
        };
        let link = invite.to_link().unwrap();
        assert!(valid_tv_setup_link(link.clone()));
        assert!(!valid_tv_setup_link(format!(" {link}")));
        assert!(!valid_tv_setup_link(format!("{link}#fragment")));
        assert!(!valid_tv_setup_link(tv_setup::INVITE_PREFIX.into()));
    }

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

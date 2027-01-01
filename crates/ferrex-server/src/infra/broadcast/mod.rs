//! Broadcasts are distinct from finite personal Channels. An operator must
//! configure the allowed endpoints and storage before any network or disk use.
mod captions;
mod capture;
mod catalogue;
pub(crate) use catalogue::home as recording_library;
mod compatible;
mod config;
pub(crate) use config::admin;
mod disk;
mod feed;
mod guide;
mod host;
mod individual;
mod languages;
mod lineup;
mod network;
mod positions;
mod runtime;
mod schedule;
mod screens;
mod service;
mod shelf;
pub(crate) use host::Host;
pub use host::start;
pub(crate) use service::Service;
mod tuner;
pub use tuner::Audience;
mod xtream;
pub use config::{CaptureMode, Settings, Source, StoragePolicy};
pub use lineup::{Channel, Directory};
pub use network::source_id;

use async_trait::async_trait;
use ferrex_core::api::types::broadcast as wire;
use std::sync::Arc;
use tokio::io::AsyncRead;
use uuid::Uuid;

/// Errors at this boundary must be safe to show to a viewer. Never pass
/// reqwest, TOML, XML input or ffmpeg stderr through it.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum Problem {
    #[error("Check live-tv.toml and the recording directory")]
    Config,
    #[error("Use an absolute file path or an HTTP(S) endpoint")]
    Address,
    #[error("An additional stream origin needs administrator approval")]
    Origin,
    #[error("The source is unreachable. Check its address and try again")]
    Access,
    #[error("Check the account and the provider's Live TV permission")]
    Login,
    #[error(
        "No tuner is free. Stop another stream or change the recording time"
    )]
    Busy,
    #[error(
        "A recording needed this tuner. You can finish watching buffered video or choose another channel."
    )]
    Released,
    #[error("The source exceeded the import limit")]
    Large,
    #[error(
        "This provider supplies schedules by station. Listings load as you browse."
    )]
    StationGuide,
    #[error(
        "Programme information is loading. You can watch or set a timer now."
    )]
    LoadingGuide,
    #[error("The provider returned an unreadable channel list or guide")]
    Format,
    #[error("No usable channels. Check the stream origins and encryption")]
    Empty,
    #[error("This programme or channel is no longer available")]
    Gone,
    #[error("The stream is encrypted or in an unsupported format")]
    Unsupported,
    #[error("The signal stopped. Check the tuner or provider and retry")]
    Signal,
    #[error(
        "A video segment exceeds the live buffer. Increase the buffer size or use compatible mode"
    )]
    Buffer,
    #[error("The live video converter could not start. Check FFmpeg")]
    Converter,
    #[error(
        "Recording storage is unavailable or full. Free space or adjust the limit"
    )]
    Storage,
}

pub type Result<T> = std::result::Result<T, Problem>;

/// An open reader retains the shared account lease until the last consumer
/// releases this tune. Decoding and XMLTV parsing happen on the live side.
pub type Reader = Box<dyn AsyncRead + Send + Unpin>;

/// Narrow adapter for the shared source service. No account secrets in the
/// channel store. Implementations must enforce live access on every operation.
#[async_trait]
pub trait Provider: Send + Sync {
    /// An origin's audience is an upper bound on access to its live feeds.
    /// Deny a tune if the shared service cannot confirm this grant.
    async fn may_watch(&self, origin: Uuid, user: Uuid) -> bool;
    async fn directory(&self, origin: Uuid) -> Result<Vec<ProviderStation>>;
    async fn guide(&self, origin: Uuid) -> Result<String>;
    async fn short_guide(
        &self,
        _origin: Uuid,
        _stream: u64,
        _channel: Uuid,
    ) -> Result<Vec<wire::Programme>> {
        Err(Problem::Unsupported)
    }
    /// Last known account limits from the local provider store. Include
    /// disabled accounts as zero. A missing value keeps the directory estimate.
    async fn limits(&self) -> std::collections::HashMap<Uuid, u16> {
        std::collections::HashMap::new()
    }
    async fn capacity(&self, origin: Uuid) -> Result<(Option<u16>, u16)>;
    /// Acquire the provider connection first, then check that its current
    /// audience includes a consumer before opening the upstream stream.
    async fn tune(
        &self,
        origin: Uuid,
        stream: u64,
        audience: &Audience,
    ) -> Result<Reader>;
}

#[derive(Debug, Clone)]
pub struct ProviderStation {
    pub stream: u64,
    pub name: String,
    pub number: String,
    pub group: Option<String>,
    pub guide_id: Option<String>,
}

pub type Accounts = Arc<dyn Provider>;

#[cfg(test)]
mod tests;

//! An album comparison uses catalog identities and release IDs. Clients
//! never supply metadata to publish or addresses to retrieve.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Filters apply only to comparisons already stored for this library.
/// A release a person can choose still needs explicit confirmation.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Filters {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<ReviewStage>,
    #[serde(default)]
    pub missing_cover: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStage {
    Ready,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub library: Uuid,
    pub after: Option<Uuid>,
    /// Literal album title or artist substring in the library's saved comparisons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Filters>,
    pub decided: bool,
    pub decision: Option<Decision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub album: Uuid,
    pub revision: i64,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Choose(Uuid),
    Skip,
    Undo,
    Retry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    /// Stored evidence remains available after a library stops matching.
    #[serde(default)]
    pub lookup_disabled: bool,
    /// Missing on servers that only support a literal query. Clients
    /// offer the additional filters after seeing this acknowledgement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Filters>,
    pub items: Vec<Album>,
    pub next: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub album: Uuid,
    pub revision: i64,
    pub title: String,
    pub artist: String,
    pub edition: String,
    pub tracks: Vec<Track>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<Diagnostic>,
    /// Only the current edition's cached, unsuccessful front lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Diagnostic>,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<Uuid>,
    pub skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: Uuid,
    pub title: String,
    pub artist: String,
    pub edition: String,
    pub differences: Vec<String>,
    pub tracks: Vec<Track>,
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Zero indicates an unknown local position.
    pub disc: u32,
    pub position: u32,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
}

/// The reference is fixed on the server. The library is for authorization only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub library: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Tags,
    Search,
    Release,
    Edition,
    Cover,
    Reference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    LocalEvidence,
    Dns,
    Tls,
    Connect,
    Timeout,
    Transport,
    Http,
    RateLimited,
    IpLimited,
    AgentLimited,
    ProviderBusy,
    SearchBusy,
    Cooldown,
    Parse,
    TooLarge,
    NoResults,
    Uncertain,
    CoverMiss,
}

/// Closed vocabulary only. No upstream text, URLs, query terms or contact details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub stage: Stage,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// The prior refusal that paused the shared client, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_cause: Option<Status>,
    /// Earliest retry, in UTC. A reference check is never retried automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Diagnostic {
    pub fn new(stage: Stage, status: Status) -> Self {
        Self {
            stage,
            status,
            http_status: None,
            cooldown_cause: None,
            retry_at: None,
        }
    }

    pub fn can_retry(&self) -> bool {
        self.retry_at.is_none()
            && matches!(
                self.status,
                Status::Http | Status::Parse | Status::TooLarge | Status::Tls
            )
    }
}
